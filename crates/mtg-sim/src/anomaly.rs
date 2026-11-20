//! Anomaly detection (spec 10): automatic checks for patterns that usually mean an engine,
//! script or pilot bug. Results are "investigate" items, never hidden.
use crate::goldfish::GameSummary;
use crate::metrics::GoldfishResults;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Anomaly {
    pub kind: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
}

/// `lands`: names of land cards (never "cast"); `hold_up`: cards the plan holds back on purpose.
/// `idle_ok`: targeted interaction (removal, counterspells) that has nothing to target against
/// passive opponents; reported once as information instead of as anomalies.
pub fn detect(
    r: &GoldfishResults,
    games: &[GameSummary],
    lands: &[String],
    hold_up: &[String],
    idle_ok: &[String],
    opponents_total_life: i32,
) -> Vec<Anomaly> {
    let mut out = vec![];
    let mut idle = vec![];
    if !r.crashed.is_empty() {
        out.push(Anomaly {
            kind: "crash".into(),
            message: format!(
                "{} games crashed (seeds {:?}); the run continued without them",
                r.crashed.len(),
                &r.crashed[..r.crashed.len().min(5)]
            ),
            games: vec![],
            card: None,
        });
    }
    for c in &r.cards {
        if lands.contains(&c.name) || hold_up.contains(&c.name) {
            continue;
        }
        // A singleton is seen by turn 6 in ~13% of games; require 15+ sightings and zero casts.
        let seen_games = (c.seen_by_6 * games.len() as f64).round() as usize;
        if seen_games >= 15 && c.cast_rate == 0.0 && idle_ok.contains(&c.name) {
            idle.push(c.name.clone());
            continue;
        }
        if seen_games >= 15 && c.cast_rate == 0.0 {
            out.push(Anomaly {
                kind: "never_cast".into(),
                message: format!("{} was in hand by turn 6 in {:.0}% of games but cast in {:.1}%. Likely an uncastable script, missing targets, or a pilot rule that never selects it.", c.name, 100.0 * c.seen_by_6, 100.0 * c.cast_rate),
                games: vec![],
                card: Some(c.name.clone()),
            });
        }
    }
    if !idle.is_empty() {
        out.push(Anomaly {
            kind: "info_idle_interaction".into(),
            message: format!(
                "never cast, as expected against passive opponents (nothing to target): {}",
                idle.join(", ")
            ),
            games: vec![],
            card: None,
        });
    }
    // Physically implausible speed: dealing the table's whole life total very early.
    let fast: Vec<usize> = games
        .iter()
        .filter(|g| g.kill_turn.map(|t| t <= 3).unwrap_or(false) && opponents_total_life >= 80)
        .map(|g| g.index)
        .collect();
    if !fast.is_empty() {
        out.push(Anomaly { kind: "implausible_kill".into(), message: format!("{} games killed {} total life by turn 3; check these replays for an engine or script error", fast.len(), opponents_total_life), games: fast.into_iter().take(5).collect(), card: None });
    }
    let long: Vec<usize> = games
        .iter()
        .filter(|g| g.actions > 20_000 || g.outcome == "cap")
        .map(|g| g.index)
        .collect();
    if !long.is_empty() {
        out.push(Anomaly {
            kind: "runaway_game".into(),
            message: format!(
                "{} games took over 20,000 actions or hit a safety cap (possible loop)",
                long.len()
            ),
            games: long.into_iter().take(5).collect(),
            card: None,
        });
    }
    let warned: Vec<usize> = games
        .iter()
        .filter(|g| !g.warnings.is_empty())
        .map(|g| g.index)
        .collect();
    if !warned.is_empty() {
        let w = games
            .iter()
            .find(|g| !g.warnings.is_empty())
            .map(|g| g.warnings[0].clone())
            .unwrap_or_default();
        out.push(Anomaly {
            kind: "engine_warning".into(),
            message: format!(
                "{} games logged engine warnings, e.g. \"{w}\"",
                warned.len()
            ),
            games: warned.into_iter().take(5).collect(),
            card: None,
        });
    }
    if let Some(l1) = r.land_drop_by_turn.first() {
        if l1.n >= 100 && l1.value < 0.6 {
            out.push(Anomaly { kind: "pilot_land_drops".into(), message: format!("land played on turn 1 in only {:.0}% of games; check mulligan and land-play logic", 100.0 * l1.value), games: vec![], card: None });
        }
    }
    if r.mulligan_rate.n >= 100 && r.mulligan_rate.value > 0.6 {
        out.push(Anomaly {
            kind: "mulligan_rate".into(),
            message: format!(
                "mulligan rate {:.0}% is unusually high; check the plan's mulligan rules",
                100.0 * r.mulligan_rate.value
            ),
            games: vec![],
            card: None,
        });
    }
    out
}

/// Re-simulate a few games and compare state hashes with the recorded ones.
pub fn determinism_check(
    db: &mtg_cards::CardDb,
    m: &crate::manifest::Manifest,
    games: &[GameSummary],
    sample: usize,
) -> Vec<Anomaly> {
    let Ok((defs, loaded)) = crate::manifest::prepare(db, m) else {
        return vec![];
    };
    let mut bad = vec![];
    for g in games
        .iter()
        .step_by((games.len() / sample.max(1)).max(1))
        .take(sample)
    {
        let mut pilot = crate::heuristic::HeuristicPilot::new(m.plan.clone());
        let r = crate::goldfish::play_game(
            g.index,
            g.seed,
            defs.clone(),
            &loaded.commanders,
            &loaded.library,
            &m.scenario,
            &mut pilot,
            false,
        );
        if r.final_hash != g.final_hash {
            bad.push(g.index);
        }
    }
    if bad.is_empty() {
        vec![]
    } else {
        vec![Anomaly {
            kind: "nondeterminism".into(),
            message: format!(
                "{} re-simulated games did not reproduce their recorded state hash",
                bad.len()
            ),
            games: bad,
            card: None,
        }]
    }
}
