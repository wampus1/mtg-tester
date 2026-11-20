//! Paired A/B comparison with common random numbers (spec 9 variance control), sample-size
//! planning and sequential stopping.
use crate::goldfish::GameSummary;
use crate::manifest::{run, Manifest};
use mtg_cards::CardDb;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedMetric {
    pub metric: String,
    pub definition: String,
    pub mean_a: f64,
    pub mean_b: f64,
    /// B minus A.
    pub diff: f64,
    pub ci_low: f64,
    pub ci_high: f64,
    pub n: usize,
    pub p_value: f64,
    /// strong | small | noise
    pub label: String,
    /// Smallest difference considered meaningful for this metric.
    pub meaningful: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Comparison {
    pub deck_a: String,
    pub deck_b: String,
    pub swaps_out: Vec<String>,
    pub swaps_in: Vec<String>,
    pub games: usize,
    pub paired: bool,
    pub metrics: Vec<PairedMetric>,
    /// Correlation of per-game kill turns between A and B (how much pairing helped).
    pub kill_turn_correlation: f64,
    /// Games needed to detect a kill-turn difference of 0.25 / 0.5 / 1.0 turns (80% power, 5% level).
    pub sample_size: Vec<(f64, usize)>,
    pub verdict: String,
}

/// Standard normal CDF (Abramowitz-Stegun 7.1.26 erf approximation, error < 1.5e-7).
pub fn phi(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.3275911 * x.abs() / std::f64::consts::SQRT_2);
    let y = 1.0
        - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t
            + 0.254829592)
            * t
            * (-(x * x / 2.0)).exp();
    if x >= 0.0 {
        0.5 * (1.0 + y)
    } else {
        0.5 * (1.0 - y)
    }
}

fn paired(metric: &str, definition: &str, a: &[f64], b: &[f64], meaningful: f64) -> PairedMetric {
    let n = a.len().min(b.len());
    let d: Vec<f64> = (0..n).map(|i| b[i] - a[i]).collect();
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let md = mean(&d);
    let sd = if n > 1 {
        (d.iter().map(|x| (x - md).powi(2)).sum::<f64>() / (n - 1) as f64).sqrt()
    } else {
        f64::NAN
    };
    let se = sd / (n as f64).sqrt();
    let (lo, hi) = (md - 1.96 * se, md + 1.96 * se);
    let p = if se > 0.0 {
        2.0 * (1.0 - phi((md / se).abs()))
    } else if md == 0.0 {
        1.0
    } else {
        0.0
    };
    let label = if lo > 0.0 || hi < 0.0 {
        if md.abs() >= meaningful {
            "strong"
        } else {
            "small"
        }
    } else {
        "noise"
    };
    PairedMetric {
        metric: metric.into(),
        definition: definition.into(),
        mean_a: mean(&a[..n]),
        mean_b: mean(&b[..n]),
        diff: md,
        ci_low: lo,
        ci_high: hi,
        n,
        p_value: p,
        label: label.into(),
        meaningful,
    }
}

fn series(g: &[GameSummary], limit: u32) -> Vec<(String, String, Vec<f64>, f64)> {
    let cens = |x: Option<u32>| x.map(|t| t as f64).unwrap_or(limit as f64 + 1.0);
    vec![
        (
            "kill_turn".into(),
            "turn all opponents were eliminated (no kill = turn limit + 1)".into(),
            g.iter().map(|x| cens(x.kill_turn)).collect(),
            0.25,
        ),
        (
            "kill_by_turn_10".into(),
            "share of games with a kill by turn 10".into(),
            g.iter()
                .map(|x| x.kill_turn.map(|t| (t <= 10) as u8 as f64).unwrap_or(0.0))
                .collect(),
            0.03,
        ),
        (
            "first_elimination_turn".into(),
            "turn of the first opponent elimination (censored)".into(),
            g.iter().map(|x| cens(x.first_kill_turn)).collect(),
            0.25,
        ),
        (
            "commander_cast_turn".into(),
            "turn of the first commander cast (censored)".into(),
            g.iter().map(|x| cens(x.commander_cast_turn)).collect(),
            0.25,
        ),
        (
            "mana_screw".into(),
            "share with fewer than 3 lands at turn 4".into(),
            g.iter()
                .map(|x| {
                    x.samples
                        .iter()
                        .find(|s| s.turn == 4)
                        .map(|s| (s.lands < 3) as u8 as f64)
                        .unwrap_or(0.0)
                })
                .collect(),
            0.02,
        ),
        (
            "damage_by_turn_8".into(),
            "total damage dealt to opponents by the end of turn 8".into(),
            g.iter()
                .map(|x| x.damage.iter().take(8).sum::<i32>() as f64)
                .collect(),
            5.0,
        ),
    ]
}

pub fn compare_runs(
    ma: &Manifest,
    ga: &[GameSummary],
    mb: &Manifest,
    gb: &[GameSummary],
    paired_seeds: bool,
) -> Comparison {
    let limit = ma.scenario.turn_limit;
    let n = ga.len().min(gb.len());
    let sa = series(&ga[..n], limit);
    let sb = series(&gb[..n], limit);
    let metrics: Vec<PairedMetric> = sa
        .iter()
        .zip(sb.iter())
        .map(|(a, b)| paired(&a.0, &a.1, &a.2, &b.2, a.3))
        .collect();
    let (ka, kb) = (&sa[0].2, &sb[0].2);
    let corr = correlation(ka, kb);
    let k = &metrics[0];
    let sd = (k.ci_high - k.ci_low) / (2.0 * 1.96) * (k.n as f64).sqrt();
    let sample_size = [0.25, 0.5, 1.0]
        .iter()
        .map(|&d| (d, (((1.96 + 0.8416) * sd / d).powi(2)).ceil() as usize))
        .collect();
    let ids = |m: &Manifest| -> std::collections::BTreeMap<String, u32> {
        m.deck
            .mainboard
            .iter()
            .chain(m.deck.commanders.iter())
            .map(|e| (e.name.clone(), e.qty))
            .collect()
    };
    let (ia, ib) = (ids(ma), ids(mb));
    let swaps_out: Vec<String> = ia
        .iter()
        .filter(|(k, v)| ib.get(*k).copied().unwrap_or(0) < **v)
        .map(|(k, _)| k.clone())
        .collect();
    let swaps_in: Vec<String> = ib
        .iter()
        .filter(|(k, v)| ia.get(*k).copied().unwrap_or(0) < **v)
        .map(|(k, _)| k.clone())
        .collect();
    let verdict = match k.label.as_str() {
        "strong" => format!(
            "B kills {} by {:.2} turns on average (95% CI {:.2} to {:.2}, {} paired games). This difference is larger than the {:.2}-turn threshold and is unlikely to be noise.",
            if k.diff < 0.0 { "faster" } else { "slower" },
            k.diff.abs(),
            k.ci_low,
            k.ci_high,
            k.n,
            k.meaningful
        ),
        "small" => format!("B differs from A by {:.2} turns (95% CI {:.2} to {:.2}): detectable but smaller than {:.2} turns, so it hardly matters in practice.", k.diff, k.ci_low, k.ci_high, k.meaningful),
        _ => format!("No detectable difference in kill turn ({:+.2} turns, 95% CI {:.2} to {:.2}, {} games). More games or a larger change would be needed.", k.diff, k.ci_low, k.ci_high, k.n),
    };
    Comparison {
        deck_a: ma.deck.name.clone(),
        deck_b: mb.deck.name.clone(),
        swaps_out,
        swaps_in,
        games: n,
        paired: paired_seeds,
        metrics,
        kill_turn_correlation: corr,
        sample_size,
        verdict,
    }
}

fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len().min(b.len()) as f64;
    let ma = a.iter().sum::<f64>() / n;
    let mb = b.iter().sum::<f64>() / n;
    let cov: f64 = a.iter().zip(b).map(|(x, y)| (x - ma) * (y - mb)).sum();
    let va: f64 = a.iter().map(|x| (x - ma).powi(2)).sum();
    let vb: f64 = b.iter().map(|y| (y - mb).powi(2)).sum();
    if va == 0.0 || vb == 0.0 {
        return f64::NAN;
    }
    cov / (va * vb).sqrt()
}

/// Run a paired comparison. With `paired_seeds`, both decks use the same game seeds and aligned
/// libraries; otherwise B uses independent seeds (a control for the procedure itself).
/// Sequential stopping: run in batches until the kill-turn CI half-width is below `target_half_width`
/// or `max_games` is reached.
pub fn compare(
    db: &CardDb,
    a: &Manifest,
    b: &Manifest,
    paired_seeds: bool,
    batch: usize,
    max_games: usize,
    target_half_width: Option<f64>,
) -> anyhow::Result<(Comparison, Vec<GameSummary>, Vec<GameSummary>)> {
    let reference = crate::decks::library_reference(&a.deck);
    let mut ma = a.clone();
    let mut mb = b.clone();
    ma.align_library = Some(reference.clone());
    mb.align_library = Some(reference);
    mb.master_seed = ma.master_seed;
    if !paired_seeds {
        mb.seed_offset = 1_000_000_000;
    }
    let mut ga: Vec<GameSummary> = vec![];
    let mut gb: Vec<GameSummary> = vec![];
    loop {
        let start = ga.len();
        let n = batch.min(max_games - start);
        let (mut ba, mut bb) = (ma.clone(), mb.clone());
        ba.seed_offset += start as u64;
        bb.seed_offset += start as u64;
        ba.games = n;
        bb.games = n;
        let ra = run(db, &ba, &[], None)?;
        let rb = run(db, &bb, &[], None)?;
        ga.extend(ra.games);
        gb.extend(rb.games);
        let c = compare_runs(&ma, &ga, &mb, &gb, paired_seeds);
        let half = (c.metrics[0].ci_high - c.metrics[0].ci_low) / 2.0;
        let done = ga.len() >= max_games || target_half_width.map(|t| half <= t).unwrap_or(true);
        if done {
            return Ok((c, ga, gb));
        }
    }
}

impl Comparison {
    pub fn to_markdown(&self) -> String {
        let mut s = format!(
            "# Comparison: {} (A) vs {} (B)\n\n",
            self.deck_a, self.deck_b
        );
        s.push_str(&format!(
            "Swapped out: {}. Swapped in: {}.\n\n",
            if self.swaps_out.is_empty() {
                "none".into()
            } else {
                self.swaps_out.join(", ")
            },
            if self.swaps_in.is_empty() {
                "none".into()
            } else {
                self.swaps_in.join(", ")
            }
        ));
        s.push_str(&format!("**Verdict:** {}\n\n", self.verdict));
        s.push_str(&format!(
            "{} games per deck, {} seeds (common random numbers{}). Kill-turn correlation between paired games: {:.2}.\n\n",
            self.games,
            if self.paired { "paired" } else { "independent" },
            if self.paired { ", aligned libraries" } else { " not used" },
            self.kill_turn_correlation
        ));
        s.push_str(
            "| Metric | A | B | B − A | 95% CI | p | Label |\n|---|---:|---:|---:|---:|---:|---|\n",
        );
        for m in &self.metrics {
            s.push_str(&format!(
                "| {} | {:.3} | {:.3} | {:+.3} | {:+.3} to {:+.3} | {:.3} | {} |\n",
                m.metric, m.mean_a, m.mean_b, m.diff, m.ci_low, m.ci_high, m.p_value, m.label
            ));
        }
        s.push_str("\nLabels: strong = interval excludes 0 and the difference exceeds the meaningful threshold; small = excludes 0 but below threshold; noise = interval includes 0. Several metrics are tested at once, so a single 'small' result at p near 0.05 can be chance.\n\n");
        s.push_str(
            "Sample size planner (paired, 80% power, 5% level, using this run's variability):\n\n",
        );
        for (d, n) in &self.sample_size {
            s.push_str(&format!(
                "- detect a {d:.2}-turn kill-turn difference: about {n} games\n"
            ));
        }
        s.push_str("\nGoldfish only: passive opponents. A change that helps here may not help against interaction.\n");
        s
    }
}

/// Resilience: the same deck and seeds in goldfish vs. against a scripted disruption model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Resilience {
    pub deck: String,
    pub preset: crate::opponents::DisruptionModel,
    pub provenance: String,
    pub games: usize,
    pub comparison: Comparison,
    pub loss_rate: crate::stats::MetricResult,
    pub kill_rate_goldfish: crate::stats::MetricResult,
    pub kill_rate_disrupted: crate::stats::MetricResult,
    pub commander_removed_rate: crate::stats::MetricResult,
    pub mean_recovery_turns: Option<f64>,
    /// Kill-by-limit rate in disrupted games where the commander was removed vs. not (confounded).
    pub kill_rate_commander_removed: Option<crate::stats::MetricResult>,
    pub kill_rate_commander_kept: Option<crate::stats::MetricResult>,
    pub top_targets: Vec<(String, usize)>,
}

pub fn resilience(db: &CardDb, base: &Manifest, preset_name: &str) -> anyhow::Result<Resilience> {
    let (model, provenance) = crate::opponents::preset(preset_name)?;
    let mut disrupted = base.clone();
    disrupted.scenario.disruption = Some(model.clone());
    disrupted.scenario_kind = "pod-scripted".into();
    let (c, ga, gb) = compare(db, base, &disrupted, true, base.games, base.games, None)?;
    let n = gb.len();
    let k = |g: &[GameSummary]| g.iter().filter(|x| x.kill_turn.is_some()).count();
    let removed: Vec<&GameSummary> = gb.iter().filter(|g| g.commander_removed > 0).collect();
    let kept: Vec<&GameSummary> = gb.iter().filter(|g| g.commander_removed == 0).collect();
    let rec: Vec<f64> = gb
        .iter()
        .flat_map(|g| g.commander_recovery.iter().map(|x| *x as f64))
        .collect();
    let mut targets: std::collections::BTreeMap<String, usize> = Default::default();
    for g in &gb {
        for (_, d) in &g.disruption {
            if let Some(name) = d
                .strip_prefix("destroyed ")
                .or(d.strip_prefix("exiled "))
                .or(d.strip_prefix("countered "))
            {
                *targets
                    .entry(name.trim_end_matches(" (commander)").to_string())
                    .or_default() += 1;
            }
        }
    }
    let mut top: Vec<(String, usize)> = targets.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    top.truncate(8);
    let def = "share of games where all opponents were eliminated within the turn limit";
    Ok(Resilience {
        deck: base.deck.name.clone(),
        preset: model,
        provenance,
        games: n,
        comparison: c,
        loss_rate: crate::stats::proportion(
            "loss_rate",
            gb.iter().filter(|g| g.outcome == "loss").count(),
            n,
            "share of games the deck under test lost (opponent clock)",
        ),
        kill_rate_goldfish: crate::stats::proportion("kill_rate_goldfish", k(&ga), ga.len(), def),
        kill_rate_disrupted: crate::stats::proportion("kill_rate_disrupted", k(&gb), n, def),
        commander_removed_rate: crate::stats::proportion(
            "commander_removed",
            removed.len(),
            n,
            "share of games where the commander was removed at least once",
        ),
        mean_recovery_turns: if rec.is_empty() {
            None
        } else {
            Some(rec.iter().sum::<f64>() / rec.len() as f64)
        },
        kill_rate_commander_removed: (removed.len() >= 20).then(|| {
            crate::stats::proportion(
                "kill_rate_commander_removed",
                removed.iter().filter(|g| g.kill_turn.is_some()).count(),
                removed.len(),
                def,
            )
        }),
        kill_rate_commander_kept: (kept.len() >= 20).then(|| {
            crate::stats::proportion(
                "kill_rate_commander_kept",
                kept.iter().filter(|g| g.kill_turn.is_some()).count(),
                kept.len(),
                def,
            )
        }),
        top_targets: top,
    })
}

impl Resilience {
    pub fn to_markdown(&self) -> String {
        let p = |m: &crate::stats::MetricResult| {
            format!(
                "{:.0}% ({:.0}–{:.0}%)",
                100.0 * m.value,
                100.0 * m.ci_low,
                100.0 * m.ci_high
            )
        };
        let k = &self.comparison.metrics[0];
        let mut s = format!(
            "# Resilience: {} against the '{}' opponent preset\n\n",
            self.deck, self.preset.preset
        );
        s.push_str(&format!(
            "{} paired games (same seeds with and without disruption).\n\n- Kill within the turn limit: {} in goldfish vs {} with disruption.\n- Kill turn changes by {:+.2} turns (95% CI {:+.2} to {:+.2}; no kill counts as turn limit + 1).\n- The deck lost to the opponents' clock in {} of games.\n- Commander removed at least once in {} of games; mean {} turns from removal to recast.\n",
            self.games,
            p(&self.kill_rate_goldfish),
            p(&self.kill_rate_disrupted),
            k.diff,
            k.ci_low,
            k.ci_high,
            p(&self.loss_rate),
            p(&self.commander_removed_rate),
            self.mean_recovery_turns.map(|x| format!("{x:.1}")).unwrap_or("n/a".into())
        ));
        if let (Some(a), Some(b)) = (
            &self.kill_rate_commander_removed,
            &self.kill_rate_commander_kept,
        ) {
            s.push_str(&format!("- Commander dependence (naive, confounded): kill rate {} when the commander was removed vs {} when it was not.\n", p(a), p(b)));
        }
        if !self.top_targets.is_empty() {
            s.push_str(&format!(
                "- Most frequently removed or countered: {}.\n",
                self.top_targets
                    .iter()
                    .map(|(n, c)| format!("{n} ({c})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        let m = &self.preset;
        s.push_str(&format!(
            "\nPreset values: {} removal from turn {} (chance {:.0}% per end step, {}{}), {} sweeper(s) from turn {} when you have {}+ creatures ({:.0}%), {} counterspell(s) for spells of mana value {}+ ({:.0}%), clock {} damage per turn from turn {}. Bracket {}.\n\nProvenance: {}\n",
            m.removal, m.removal_from_turn, 100.0 * m.removal_chance, if m.exile { "exile" } else { "destroy" }, if m.commander_first { ", commander first" } else { "" }, m.sweepers, m.sweeper_from_turn, m.sweeper_min_creatures, 100.0 * m.sweeper_chance, m.counters, m.counter_min_mv, 100.0 * m.counter_chance, m.clock_per_turn, m.clock_from_turn, m.bracket, self.provenance
        ));
        s.push_str("\nLimits: the opponents are a disruption model, not real decks. They do not block, have no board, and target by a fixed threat score. Use this to see how much the deck depends on its commander and key pieces, not to predict win rates at a real table.\n");
        s
    }
}
