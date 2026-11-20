//! Aggregate goldfish metrics with uncertainty (definitions in docs/metrics.md).
use crate::goldfish::GameSummary;
use crate::stats::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardPerf {
    pub name: String,
    pub games: usize,
    /// Share of games where the card was seen (in hand) by turn 6.
    pub seen_by_6: f64,
    /// Share of games where it was cast or played at least once.
    pub cast_rate: f64,
    pub mean_cast_turn: Option<f64>,
    /// Of games where it was seen by turn 6, share where it was never cast.
    pub dead_rate: Option<f64>,
    /// Mean kill turn when cast by turn 4 vs. not (naive comparison; confounded).
    pub kill_turn_if_cast_by_4: Option<f64>,
    pub kill_turn_otherwise: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailureRow {
    pub cause: String,
    pub games: usize,
    pub share_of_slow: f64,
    pub examples: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineRow {
    pub turn: u32,
    pub n: usize,
    pub lands: f64,
    pub mana_available: f64,
    pub mana_spent: f64,
    pub artifacts: f64,
    pub creatures: f64,
    pub power: f64,
    pub hand: f64,
    pub damage: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoldfishResults {
    pub games: usize,
    pub crashed: Vec<u64>,
    pub outcomes: BTreeMap<String, usize>,
    pub kill_by_turn: Vec<MetricResult>,
    /// Median kill turn over all games; games without a kill count as turn_limit + 1 (censored).
    pub median_kill_turn: MetricResult,
    pub mean_kill_turn_when_killed: MetricResult,
    pub first_kill_median: MetricResult,
    pub commander_cast_median: MetricResult,
    pub commander_cast_by_turn: Vec<MetricResult>,
    pub mulligan_rate: MetricResult,
    pub land_drop_by_turn: Vec<MetricResult>,
    pub mana_screw: MetricResult,
    pub color_screw: MetricResult,
    pub flood: MetricResult,
    pub timeline: Vec<TimelineRow>,
    pub failures: Vec<FailureRow>,
    pub slow_threshold: f64,
    pub cards: Vec<CardPerf>,
    pub batch_medians: Vec<f64>,
}

pub fn aggregate(
    games: &[GameSummary],
    crashed: Vec<u64>,
    turn_limit: u32,
    seed: u64,
) -> GoldfishResults {
    let n = games.len();
    let mut outcomes = BTreeMap::new();
    for g in games {
        *outcomes.entry(g.outcome.clone()).or_default() += 1;
    }
    let censored: Vec<f64> = games
        .iter()
        .map(|g| {
            g.kill_turn
                .map(|t| t as f64)
                .unwrap_or(turn_limit as f64 + 1.0)
        })
        .collect();
    let killed: Vec<f64> = games
        .iter()
        .filter_map(|g| g.kill_turn.map(|t| t as f64))
        .collect();
    let kill_by_turn = (1..=turn_limit).map(|t| proportion(&format!("kill_by_turn_{t}"), games.iter().filter(|g| g.kill_turn.map(|k| k <= t).unwrap_or(false)).count(), n, "share of games where all opponents were eliminated by the end of the deck's turn t")).collect();
    let mut median_kill = median_ci("median_kill_turn", &censored, "median turn by which all opponents are eliminated; games without a kill count as turn limit + 1", seed);
    if killed.len() < n {
        median_kill.caveats.push(format!(
            "{} of {} games had no kill within {} turns (censored)",
            n - killed.len(),
            n,
            turn_limit
        ));
    }
    let first: Vec<f64> = games
        .iter()
        .map(|g| {
            g.first_kill_turn
                .map(|t| t as f64)
                .unwrap_or(turn_limit as f64 + 1.0)
        })
        .collect();
    let cmd: Vec<f64> = games
        .iter()
        .map(|g| {
            g.commander_cast_turn
                .map(|t| t as f64)
                .unwrap_or(turn_limit as f64 + 1.0)
        })
        .collect();
    let commander_cast_by_turn = (1..=8)
        .map(|t| {
            proportion(
                &format!("commander_cast_by_turn_{t}"),
                games
                    .iter()
                    .filter(|g| g.commander_cast_turn.map(|c| c <= t).unwrap_or(false))
                    .count(),
                n,
                "share of games with the commander cast by turn t",
            )
        })
        .collect();
    let land_drop_by_turn = (1..=8)
        .map(|t| {
            let eligible: Vec<&GameSummary> = games
                .iter()
                .filter(|g| g.land_drops.len() >= t as usize)
                .collect();
            proportion(
                &format!("land_drop_turn_{t}"),
                eligible
                    .iter()
                    .filter(|g| g.land_drops[t as usize - 1])
                    .count(),
                eligible.len(),
                "share of games (that reached turn t) with a land played on turn t",
            )
        })
        .collect();
    let at = |g: &GameSummary, t: u32| g.samples.iter().find(|s| s.turn == t).cloned();
    let screw = games
        .iter()
        .filter(|g| at(g, 4).map(|s| s.lands < 3).unwrap_or(false))
        .count();
    let color = games
        .iter()
        .filter(|g| {
            g.samples
                .iter()
                .filter(|s| (2..=5).contains(&s.turn))
                .any(|s| s.blocked > 0 && s.castable == 0)
        })
        .count();
    let flood = games
        .iter()
        .filter(|g| {
            at(g, 7)
                .map(|s| s.lands >= 8 && s.hand <= 1)
                .unwrap_or(false)
        })
        .count();
    let mut timeline = vec![];
    for t in 1..=turn_limit.min(15) {
        let ss: Vec<_> = games.iter().filter_map(|g| at(g, t)).collect();
        if ss.is_empty() {
            continue;
        }
        let m = |f: &dyn Fn(&crate::goldfish::TurnSample) -> f64| {
            ss.iter().map(|s| f(s)).sum::<f64>() / ss.len() as f64
        };
        let spent: Vec<f64> = games
            .iter()
            .filter_map(|g| g.mana_spent.get(t as usize - 1).map(|x| *x as f64))
            .collect();
        let dmg: Vec<f64> = games
            .iter()
            .filter_map(|g| g.damage.get(t as usize - 1).map(|x| *x as f64))
            .collect();
        timeline.push(TimelineRow {
            turn: t,
            n: ss.len(),
            lands: m(&|s| s.lands as f64),
            mana_available: m(&|s| s.mana as f64),
            mana_spent: mean(&spent),
            artifacts: m(&|s| s.artifacts as f64),
            creatures: m(&|s| s.creatures as f64),
            power: m(&|s| s.power as f64),
            hand: m(&|s| s.hand as f64),
            damage: mean(&dmg),
        });
    }
    // Failure taxonomy over slow games: no kill, or kill slower than the median.
    let med = median(&censored);
    let slow: Vec<&GameSummary> = games
        .iter()
        .filter(|g| g.kill_turn.map(|k| k as f64 > med).unwrap_or(true))
        .collect();
    let mut causes: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for g in &slow {
        if let Some(f) = &g.failure {
            causes.entry(f.clone()).or_default().push(g.index);
        }
    }
    let mut failures: Vec<FailureRow> = causes
        .into_iter()
        .map(|(cause, v)| FailureRow {
            cause,
            games: v.len(),
            share_of_slow: v.len() as f64 / slow.len().max(1) as f64,
            examples: v.into_iter().take(3).collect(),
        })
        .collect();
    failures.sort_by(|a, b| b.games.cmp(&a.games).then(a.cause.cmp(&b.cause)));
    // Card performance.
    let mut names: std::collections::BTreeSet<String> = Default::default();
    for g in games {
        names.extend(g.seen.keys().cloned());
        names.extend(g.first_cast.keys().cloned());
    }
    let mut cards = vec![];
    for name in names {
        let seen6: Vec<&GameSummary> = games
            .iter()
            .filter(|g| g.seen.get(&name).map(|&t| t <= 6).unwrap_or(false))
            .collect();
        let cast: Vec<&GameSummary> = games
            .iter()
            .filter(|g| g.plays_by_card.contains_key(&name))
            .collect();
        let turns: Vec<f64> = games
            .iter()
            .filter_map(|g| g.first_cast.get(&name).map(|&t| t as f64))
            .collect();
        let dead = if seen6.is_empty() {
            None
        } else {
            Some(
                seen6
                    .iter()
                    .filter(|g| !g.plays_by_card.contains_key(&name))
                    .count() as f64
                    / seen6.len() as f64,
            )
        };
        let early: Vec<f64> = games
            .iter()
            .filter(|g| g.first_cast.get(&name).map(|&t| t <= 4).unwrap_or(false))
            .map(|g| {
                g.kill_turn
                    .map(|t| t as f64)
                    .unwrap_or(turn_limit as f64 + 1.0)
            })
            .collect();
        let other: Vec<f64> = games
            .iter()
            .filter(|g| !g.first_cast.get(&name).map(|&t| t <= 4).unwrap_or(false))
            .map(|g| {
                g.kill_turn
                    .map(|t| t as f64)
                    .unwrap_or(turn_limit as f64 + 1.0)
            })
            .collect();
        cards.push(CardPerf {
            name,
            games: n,
            seen_by_6: seen6.len() as f64 / n.max(1) as f64,
            cast_rate: cast.len() as f64 / n.max(1) as f64,
            mean_cast_turn: if turns.is_empty() {
                None
            } else {
                Some(mean(&turns))
            },
            dead_rate: dead,
            kill_turn_if_cast_by_4: if early.len() >= 20 {
                Some(mean(&early))
            } else {
                None
            },
            kill_turn_otherwise: if early.len() >= 20 && other.len() >= 20 {
                Some(mean(&other))
            } else {
                None
            },
        });
    }
    cards.sort_by(|a, b| {
        b.cast_rate
            .partial_cmp(&a.cast_rate)
            .unwrap()
            .then(a.name.cmp(&b.name))
    });
    // Between-batch variability: 5 interleaved batches.
    let k = 5.min(n.max(1));
    let batch_medians = (0..k)
        .map(|b| {
            median(
                &censored
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| i % k == b)
                    .map(|(_, x)| *x)
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    GoldfishResults {
        games: n,
        crashed,
        outcomes,
        kill_by_turn,
        median_kill_turn: median_kill,
        mean_kill_turn_when_killed: mean_ci("mean_kill_turn_when_killed", &killed, "mean kill turn over games that killed (excludes games without a kill)"),
        first_kill_median: median_ci("median_first_elimination_turn", &first, "median turn of the first opponent elimination (censored at turn limit + 1)", seed + 1),
        commander_cast_median: median_ci("median_commander_cast_turn", &cmd, "median turn of the first commander cast (censored)", seed + 2),
        commander_cast_by_turn,
        mulligan_rate: proportion("mulligan_rate", games.iter().filter(|g| g.mulligans > 0).count(), n, "share of games with at least one mulligan (the free first mulligan counts)"),
        land_drop_by_turn,
        mana_screw: proportion("mana_screw", screw, n, "fewer than 3 lands on the battlefield at the start of turn 4's main phase"),
        color_screw: proportion("color_screw", color, n, "on some turn 2-5, a spell in hand was affordable but uncastable (colors/timing) and nothing else was castable"),
        flood: proportion("mana_flood", flood, n, "8 or more lands and at most 1 card in hand at turn 7"),
        timeline,
        failures,
        slow_threshold: med,
        cards,
        batch_medians,
    }
}
