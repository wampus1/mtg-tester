//! Full AI pods (spec 8): real opponent decks, each with its own Plan Profile and pilot.
use crate::decks::{load_deck, DefTable, UnsupportedPolicy};
use crate::heuristic::HeuristicPilot;
use crate::pilot::Pilot;
use crate::plan::PlanProfile;
use crate::stats::{proportion, MetricResult};
use mtg_cards::{CardDb, Deck};
use mtg_engine::{GameConfig, GameOutcome, PlayerKind, PlayerSetup};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PodGame {
    pub index: usize,
    pub seed: u64,
    /// Player index of the winner (decks are players 0..n), None for a draw.
    pub winner: Option<u8>,
    pub turns: u32,
    /// Seat position (0 = goes first) of each player.
    pub seat_of: Vec<u8>,
    /// (player, global turn) in elimination order.
    pub eliminations: Vec<(u8, u32)>,
    pub final_hash: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PodResults {
    pub decks: Vec<String>,
    pub games: usize,
    pub crashed: Vec<u64>,
    pub win_rate: Vec<MetricResult>,
    pub draw_rate: MetricResult,
    pub win_rate_by_seat: Vec<MetricResult>,
    pub mean_game_turns: f64,
    pub mean_elimination_turn: Vec<Option<f64>>,
    pub script_set: String,
}

pub fn run_pod(
    db: &CardDb,
    decks: &[(Deck, PlanProfile)],
    games: usize,
    master_seed: u64,
    max_turns: u32,
) -> anyhow::Result<(PodResults, Vec<PodGame>)> {
    let forge = crate::scripts::default_forge();
    let script_set = crate::scripts::script_set_id(forge.as_deref());
    let mut table = DefTable::with_forge(forge);
    let mut setups = vec![];
    for (i, (d, _)) in decks.iter().enumerate() {
        let l = load_deck(db, d, &mut table, UnsupportedPolicy::Stub)?;
        setups.push(PlayerSetup {
            name: format!("{} ({})", d.name, i),
            kind: PlayerKind::Active,
            commanders: l.commanders,
            library: l.library,
        });
    }
    let defs = table.freeze();
    let n = decks.len();
    let outs: Vec<Result<PodGame, u64>> = (0..games)
        .into_par_iter()
        .map(|i| {
            let seed = mtg_engine::rng::derive_seed(master_seed, &format!("pod/{i}"));
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut pilots: Vec<Box<dyn Pilot>> = decks
                    .iter()
                    .map(|(_, p)| Box::new(HeuristicPilot::new(p.clone())) as Box<dyn Pilot>)
                    .collect();
                let config = GameConfig {
                    seed,
                    max_turns,
                    randomize_seats: true,
                    record_events: true,
                    ..Default::default()
                };
                let rec = crate::runner::play(
                    config,
                    defs.clone(),
                    setups.clone(),
                    &mut pilots,
                    &crate::runner::RunOptions {
                        check_invariants: false,
                    },
                );
                let st_seats = seats_from_events(&rec.events, n);
                let mut elim = vec![];
                for e in &rec.events {
                    if let mtg_engine::events::EventKind::PlayerLost { player, .. } = &e.kind {
                        elim.push((*player, e.turn));
                    }
                }
                let (winner, outcome) = match &rec.result.outcome {
                    GameOutcome::Win { player } => (Some(*player), "win".to_string()),
                    GameOutcome::Draw { reason } => (None, format!("draw: {reason}")),
                };
                PodGame {
                    index: i,
                    seed,
                    winner,
                    turns: rec.result.turn,
                    seat_of: st_seats,
                    eliminations: elim,
                    final_hash: rec.final_hash,
                    outcome,
                }
            }))
            .map_err(|_| seed)
        })
        .collect();
    let mut gs = vec![];
    let mut crashed = vec![];
    for o in outs {
        match o {
            Ok(g) => gs.push(g),
            Err(s) => crashed.push(s),
        }
    }
    let total = gs.len();
    let win_rate = (0..n)
        .map(|p| {
            proportion(
                &format!("win_rate_{}", decks[p].0.name),
                gs.iter().filter(|g| g.winner == Some(p as u8)).count(),
                total,
                "share of games won",
            )
        })
        .collect();
    let win_rate_by_seat = (0..n)
        .map(|s| {
            proportion(
                &format!("win_rate_seat_{}", s + 1),
                gs.iter()
                    .filter(|g| {
                        g.winner
                            .map(|w| g.seat_of[w as usize] == s as u8)
                            .unwrap_or(false)
                    })
                    .count(),
                total,
                "share of games won by the player in this seat (1 = first)",
            )
        })
        .collect();
    let mean_elim = (0..n)
        .map(|p| {
            let v: Vec<f64> = gs
                .iter()
                .filter_map(|g| {
                    g.eliminations
                        .iter()
                        .find(|e| e.0 == p as u8)
                        .map(|e| e.1 as f64)
                })
                .collect();
            (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
        })
        .collect();
    let res = PodResults {
        decks: decks.iter().map(|d| d.0.name.clone()).collect(),
        games: total,
        crashed,
        win_rate,
        draw_rate: proportion(
            "draw_rate",
            gs.iter().filter(|g| g.winner.is_none()).count(),
            total,
            "share of games ending in a draw (turn limit or simultaneous loss)",
        ),
        win_rate_by_seat,
        mean_game_turns: gs.iter().map(|g| g.turns as f64).sum::<f64>() / total.max(1) as f64,
        mean_elimination_turn: mean_elim,
        script_set,
    };
    Ok((res, gs))
}

fn seats_from_events(events: &[mtg_engine::events::Event], n: usize) -> Vec<u8> {
    for e in events {
        if let mtg_engine::events::EventKind::GameStart { seats, .. } = &e.kind {
            let mut pos = vec![0u8; n];
            for (i, &p) in seats.iter().enumerate() {
                pos[p as usize] = i as u8;
            }
            return pos;
        }
    }
    (0..n as u8).collect()
}

impl PodResults {
    pub fn to_markdown(&self) -> String {
        let p = |m: &MetricResult| {
            format!(
                "{:.1}% ({:.1}–{:.1}%)",
                100.0 * m.value,
                100.0 * m.ci_low,
                100.0 * m.ci_high
            )
        };
        let mut s = format!("# Pod: {} decks, {} games ({} crashed)\n\nAll seats played by the heuristic pilot ({}); seats randomized each game. Script set {}.\n\n| Deck | Win rate (95% CI) | Mean elimination turn |\n|---|---:|---:|\n", self.decks.len(), self.games, self.crashed.len(), crate::heuristic::PILOT_VERSION, self.script_set);
        for (i, d) in self.decks.iter().enumerate() {
            s.push_str(&format!(
                "| {d} | {} | {} |\n",
                p(&self.win_rate[i]),
                self.mean_elimination_turn[i]
                    .map(|x| format!("{x:.1}"))
                    .unwrap_or("-".into())
            ));
        }
        s.push_str(&format!("\nDraws: {}. Mean game length: {:.1} turns (all players' turns).\n\n| Seat | Win rate |\n|---:|---:|\n", p(&self.draw_rate), self.mean_game_turns));
        for (i, m) in self.win_rate_by_seat.iter().enumerate() {
            s.push_str(&format!("| {} | {} |\n", i + 1, p(m)));
        }
        let fair = 1.0 / self.decks.len() as f64;
        s.push_str(&format!("\nWith equal decks each would win about {:.0}%. Limits: the heuristic pilot does not hold up interaction, play politics or plan multi-turn lines; card fidelity limits apply to every deck.\n", 100.0 * fair));
        s
    }
}
