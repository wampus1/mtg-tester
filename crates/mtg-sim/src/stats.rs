//! Statistics helpers: Wilson intervals, bootstrap intervals, summaries.
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};

/// Standard metric result shape (spec Appendix A).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricResult {
    pub metric: String,
    pub value: f64,
    pub ci_low: f64,
    pub ci_high: f64,
    pub n: usize,
    pub definition: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub caveats: Vec<String>,
}

/// Wilson score interval (95%) for k successes out of n.
pub fn wilson(k: usize, n: usize) -> (f64, f64, f64) {
    if n == 0 {
        return (0.0, 0.0, 1.0);
    }
    let z = 1.959964;
    let nf = n as f64;
    let p = k as f64 / nf;
    let denom = 1.0 + z * z / nf;
    let center = (p + z * z / (2.0 * nf)) / denom;
    let half = z * ((p * (1.0 - p) / nf) + z * z / (4.0 * nf * nf)).sqrt() / denom;
    (p, (center - half).max(0.0), (center + half).min(1.0))
}

pub fn proportion(metric: &str, k: usize, n: usize, definition: &str) -> MetricResult {
    let (p, lo, hi) = wilson(k, n);
    MetricResult {
        metric: metric.into(),
        value: p,
        ci_low: lo,
        ci_high: hi,
        n,
        definition: definition.into(),
        caveats: small_sample(n),
    }
}

fn small_sample(n: usize) -> Vec<String> {
    if n < 100 {
        vec![format!("small sample (n = {n}); intervals are wide")]
    } else {
        vec![]
    }
}

pub fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        f64::NAN
    } else {
        xs.iter().sum::<f64>() / xs.len() as f64
    }
}

pub fn median(xs: &[f64]) -> f64 {
    quantile(xs, 0.5)
}

pub fn quantile(xs: &[f64], q: f64) -> f64 {
    if xs.is_empty() {
        return f64::NAN;
    }
    let mut v = xs.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pos = q * (v.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    v[lo] + (v[hi] - v[lo]) * (pos - lo as f64)
}

/// Percentile bootstrap CI (95%) of a statistic; deterministic (seeded).
pub fn bootstrap(xs: &[f64], stat: fn(&[f64]) -> f64, seed: u64, reps: usize) -> (f64, f64) {
    if xs.len() < 2 {
        return (f64::NAN, f64::NAN);
    }
    let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(seed);
    let mut stats: Vec<f64> = (0..reps)
        .map(|_| {
            let s: Vec<f64> = (0..xs.len())
                .map(|_| xs[rng.gen_range(0..xs.len())])
                .collect();
            stat(&s)
        })
        .collect();
    stats.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (quantile(&stats, 0.025), quantile(&stats, 0.975))
}

pub fn mean_ci(metric: &str, xs: &[f64], definition: &str) -> MetricResult {
    let m = mean(xs);
    let (lo, hi) = if xs.len() >= 2 {
        let sd = (xs.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (xs.len() - 1) as f64).sqrt();
        let half = 1.96 * sd / (xs.len() as f64).sqrt();
        (m - half, m + half)
    } else {
        (f64::NAN, f64::NAN)
    };
    MetricResult {
        metric: metric.into(),
        value: m,
        ci_low: lo,
        ci_high: hi,
        n: xs.len(),
        definition: definition.into(),
        caveats: small_sample(xs.len()),
    }
}

pub fn median_ci(metric: &str, xs: &[f64], definition: &str, seed: u64) -> MetricResult {
    let (lo, hi) = bootstrap(xs, median, seed, 1000);
    MetricResult {
        metric: metric.into(),
        value: median(xs),
        ci_low: lo,
        ci_high: hi,
        n: xs.len(),
        definition: definition.into(),
        caveats: small_sample(xs.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wilson_known() {
        let (p, lo, hi) = wilson(50, 100);
        assert!((p - 0.5).abs() < 1e-9);
        assert!((lo - 0.4038).abs() < 1e-3 && (hi - 0.5962).abs() < 1e-3);
        let (_, lo, hi) = wilson(0, 10);
        assert_eq!(lo, 0.0);
        assert!((hi - 0.2775).abs() < 1e-3);
    }
    #[test]
    fn quantiles() {
        let v = [1.0, 2.0, 3.0, 4.0];
        assert_eq!(median(&v), 2.5);
        assert_eq!(quantile(&v, 0.0), 1.0);
        let (lo, hi) = bootstrap(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0], median, 1, 500);
        assert!(lo <= 4.5 && hi >= 4.5);
    }
}
