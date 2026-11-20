//! Learned ranker: when should the pilot deviate from its heuristic's top play?
//!
//! Training data comes from look-ahead search (search.rs): at sampled decisions, every close
//! candidate is played out on several reshuffled futures. For each candidate `c` other than the
//! heuristic's choice `h`, the sample is (features(c), features(h), value(h) - value(c)), the
//! number of turns faster the kill was with `c`. A linear model over sparse features is fit to
//! these pairwise differences (ridge regression by SGD), so correlated tags share credit
//! jointly instead of being averaged one at a time. At play time the pilot switches from `h` to
//! the candidate with the largest predicted gain if it exceeds `margin` turns.
use mtg_engine::behavior::CardDef;
use mtg_engine::view::InfoSetView;
use mtg_engine::Action;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ranker {
    pub version: String,
    /// Minimum predicted gain (turns) to deviate from the heuristic.
    pub margin: f64,
    pub weights: BTreeMap<String, f64>,
    /// Training summary (samples, decks, fit).
    #[serde(default)]
    pub notes: Vec<String>,
}

impl Ranker {
    /// `$MTG_TESTER_DATA/ranker.json` if present.
    pub fn load_default() -> Option<std::sync::Arc<Ranker>> {
        static R: std::sync::OnceLock<Option<std::sync::Arc<Ranker>>> = std::sync::OnceLock::new();
        R.get_or_init(|| {
            let p = mtg_cards::data_dir().join("ranker.json");
            std::fs::read_to_string(p)
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .map(std::sync::Arc::new)
        })
        .clone()
    }

    pub fn score(&self, f: &[String]) -> f64 {
        f.iter()
            .map(|k| self.weights.get(k).copied().unwrap_or(0.0))
            .sum()
    }

    /// Predicted turns gained by playing the candidate with features `fc` instead of `fh`.
    pub fn predict_gain(&self, fc: &[String], fh: &[String]) -> f64 {
        self.score(fc) - self.score(fh)
    }

    pub fn fingerprint(&self) -> String {
        use sha2::Digest;
        let h = sha2::Sha256::digest(serde_json::to_vec(&self.weights).unwrap_or_default());
        mtg_cards::scryfall::hex16(&h)[..8].to_string()
    }
}

fn mv_bucket(mv: u32) -> &'static str {
    match mv {
        0..=1 => "0-1",
        2 => "2",
        3 => "3",
        4 => "4",
        5 => "5",
        _ => "6+",
    }
}

/// Sparse features of a candidate action in this situation.
pub fn features(
    view: &InfoSetView,
    defs: &[CardDef],
    a: &Action,
    tags_of: &dyn Fn(u32) -> BTreeSet<String>,
) -> Vec<String> {
    let phase = crate::phase::assess(view, defs);
    let ph = phase.phase.name();
    let mut f: Vec<String> = vec![];
    let card = match a {
        Action::Cast { card, .. } | Action::PlayLand { card, .. } => Some(*card),
        Action::Activate { source, .. } => Some(*source),
        _ => None,
    };
    let kind = match a {
        Action::Cast { .. } => "cast",
        Action::Activate { .. } => "activate",
        Action::PlayLand { .. } => "land",
        Action::PassPriority => "pass",
        _ => "other",
    };
    f.push(format!("k:{kind}"));
    f.push(format!("k:{kind}|ph:{ph}"));
    if phase.closing {
        f.push(format!("k:{kind}|closing"));
    }
    if kind == "pass" {
        let m = view.mana_available.min(8);
        f.push(format!("k:pass|mana:{m}"));
        return f;
    }
    let Some(card) = card else {
        return f;
    };
    let Some(o) = view
        .my_hand
        .iter()
        .chain(view.battlefield.iter())
        .chain(view.command.iter())
        .find(|o| o.id == card)
    else {
        return f;
    };
    let d = &defs[o.def as usize];
    let mut tags = tags_of(o.def);
    tags.extend(crate::tagspec::situational_tags(view, defs, o.def, &tags));
    f.push(format!("fid:{:?}", d.tier));
    let mv = d.front().mana_cost.mana_value();
    f.push(format!("mv:{}", mv_bucket(mv)));
    f.push(format!("mv:{}|ph:{ph}", mv_bucket(mv)));
    for t in tags.iter().filter(|t| crate::learn::functional(t)) {
        f.push(format!("t:{t}"));
        f.push(format!("t:{t}|ph:{ph}"));
    }
    if o.is_commander {
        f.push("commander".into());
    }
    f
}

/// One pairwise training sample: candidate features, heuristic-choice features, gain in turns.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sample {
    pub fc: Vec<String>,
    pub fh: Vec<String>,
    pub gain: f64,
}

/// Fit weights by SGD on squared error of `w·(fc - fh)` against `gain`, with L2 shrinkage.
/// Deterministic: samples in order, fixed epochs.
pub fn train(samples: &[Sample], epochs: usize, lr: f64, l2: f64) -> BTreeMap<String, f64> {
    let mut w: BTreeMap<String, f64> = BTreeMap::new();
    for e in 0..epochs {
        let rate = lr / (1.0 + e as f64);
        for s in samples {
            // Difference vector (features in both cancel).
            let mut diff: BTreeMap<&str, f64> = BTreeMap::new();
            for k in &s.fc {
                *diff.entry(k.as_str()).or_default() += 1.0;
            }
            for k in &s.fh {
                *diff.entry(k.as_str()).or_default() -= 1.0;
            }
            diff.retain(|_, v| *v != 0.0);
            if diff.is_empty() {
                continue;
            }
            let pred: f64 = diff
                .iter()
                .map(|(k, v)| w.get(*k).copied().unwrap_or(0.0) * v)
                .sum();
            let err = (pred - s.gain).clamp(-5.0, 5.0);
            for (k, v) in diff {
                let wk = w.entry(k.to_string()).or_default();
                *wk -= rate * (err * v + l2 * *wk);
            }
        }
    }
    w.retain(|_, v| v.abs() >= 0.005);
    w
}

/// Mean squared error and the share of samples whose gain sign is predicted correctly
/// (among samples with |gain| >= 0.25).
pub fn evaluate(w: &BTreeMap<String, f64>, samples: &[Sample]) -> (f64, f64, usize) {
    let r = Ranker {
        version: String::new(),
        margin: 0.0,
        weights: w.clone(),
        notes: vec![],
    };
    let mut se = 0.0;
    let (mut right, mut n) = (0usize, 0usize);
    for s in samples {
        let p = r.predict_gain(&s.fc, &s.fh);
        se += (p - s.gain).powi(2);
        if s.gain.abs() >= 0.25 {
            n += 1;
            if (p > 0.0) == (s.gain > 0.0) {
                right += 1;
            }
        }
    }
    (
        se / samples.len().max(1) as f64,
        right as f64 / n.max(1) as f64,
        n,
    )
}
