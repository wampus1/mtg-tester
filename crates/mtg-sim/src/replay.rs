//! Replay: re-simulate a recorded game and render its events as structured lines.
use crate::goldfish::GameSummary;
use crate::manifest::Manifest;
use mtg_engine::events::EventKind;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ReplayLine {
    pub seq: u64,
    pub turn: u32,
    /// turn | mulligan | draw | land | cast | ability | trigger | token | attack | damage | elimination | opponent | end | detail
    pub kind: String,
    pub text: String,
    /// The pilot's stated reason for this decision, if any.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Replay {
    pub game: usize,
    pub seed: u64,
    pub outcome: String,
    pub kill_turn: Option<u32>,
    pub turns: u32,
    pub failure: Option<String>,
    pub verified: String,
    pub samples: Vec<crate::goldfish::TurnSample>,
    pub lines: Vec<ReplayLine>,
}

/// Re-simulate game `game` of a run and render it. `stored_hash`: the recorded final state hash.
pub fn replay(
    db: &mtg_cards::CardDb,
    m: &Manifest,
    game: usize,
    stored_hash: Option<String>,
) -> anyhow::Result<Replay> {
    if game >= m.games {
        anyhow::bail!(
            "run has {} games (0-{}); game {game} does not exist",
            m.games,
            m.games.saturating_sub(1)
        );
    }
    let (defs, loaded) = crate::manifest::prepare(db, m)?;
    let mut pilot = crate::heuristic::HeuristicPilot::new(m.plan.clone());
    let g = crate::goldfish::play_game(
        game,
        m.game_seed(game),
        defs,
        &loaded.commanders,
        &loaded.library,
        &m.scenario,
        &mut pilot,
        true,
    );
    let verified = match &stored_hash {
        Some(h) if *h == g.final_hash => {
            "replay matches the recorded game (state hash identical)".to_string()
        }
        Some(h) => format!(
            "WARNING: replay hash {} differs from recorded {}; engine, pilot or data changed",
            g.final_hash, h
        ),
        None => "recorded game not found; showing a fresh simulation".to_string(),
    };
    Ok(Replay {
        game,
        seed: g.seed,
        outcome: g.outcome.clone(),
        kill_turn: g.kill_turn,
        turns: g.turns,
        failure: g.failure.clone(),
        verified,
        samples: g.samples.clone(),
        lines: lines(&g),
    })
}

pub fn lines(g: &GameSummary) -> Vec<ReplayLine> {
    let mut out = vec![];
    let mut reason: Option<String> = None;
    let mut own_turn = 0;
    for e in &g.events {
        let (kind, text, takes_reason): (&str, String, bool) = match &e.kind {
            EventKind::TurnStart {
                player: 0,
                player_turn,
            } => {
                own_turn = *player_turn;
                ("turn", format!("Turn {player_turn}"), false)
            }
            EventKind::PilotReason { reason: r, .. } => {
                reason = Some(r.clone());
                continue;
            }
            EventKind::Keep {
                hand, mulligans, ..
            } => (
                "mulligan",
                format!("Keep after {mulligans} mulligan(s): {}", hand.join(", ")),
                true,
            ),
            EventKind::Mulligan { count, .. } => ("mulligan", format!("Mulligan #{count}"), true),
            EventKind::Draw {
                player: 0, name, ..
            } => ("draw", format!("draw {name}"), false),
            EventKind::LandPlayed {
                player: 0, name, ..
            } => ("land", format!("play land {name}"), true),
            EventKind::SpellCast {
                name,
                cost,
                from,
                player,
                ..
            } => (
                "cast",
                format!(
                    "{}cast {name} for {cost}{}",
                    if *player != 0 {
                        format!("player {player}: ")
                    } else {
                        String::new()
                    },
                    if *from == mtg_engine::Zone::Command {
                        " from the command zone"
                    } else {
                        ""
                    }
                ),
                true,
            ),
            EventKind::AbilityActivated { name, ability, .. } => {
                ("ability", format!("activate {name}: {ability}"), true)
            }
            EventKind::TriggerQueued { name, text, .. } => {
                ("trigger", format!("trigger {name}: {text}"), false)
            }
            EventKind::TokenCreated { name, .. } => {
                ("token", format!("token {name} created"), false)
            }
            EventKind::Attack { name, target, .. } => {
                ("attack", format!("attack {target} with {name}"), true)
            }
            EventKind::Block { name, .. } => ("attack", format!("block with {name}"), true),
            EventKind::Damage {
                source_name,
                target,
                amount,
                ..
            } => (
                "damage",
                format!("{source_name} deals {amount} to {target}"),
                false,
            ),
            EventKind::External { action, target, .. } => {
                ("opponent", format!("opponents {action} {target}"), false)
            }
            EventKind::PlayerLost { player, reason: r } => (
                "elimination",
                format!("player {player} eliminated: {r}"),
                false,
            ),
            EventKind::GameOver { outcome, turn } => {
                ("end", format!("Game over on turn {turn}: {outcome}"), false)
            }
            EventKind::Resolve { name, .. } => ("detail", format!("resolve {name}"), false),
            EventKind::ZoneChange { name, from, to, .. } => {
                ("detail", format!("{name}: {from:?} -> {to:?}"), false)
            }
            EventKind::EffectApplied {
                source_name,
                effect,
            } => ("detail", format!("{source_name}: {effect}"), false),
            EventKind::Discard { name, .. } => ("detail", format!("discard {name}"), true),
            _ => continue,
        };
        out.push(ReplayLine {
            seq: e.seq,
            turn: own_turn,
            kind: kind.into(),
            text,
            reason: if takes_reason { reason.take() } else { None },
        });
    }
    out
}

pub fn read_game_hash(run_dir: &std::path::Path, game: usize) -> Option<String> {
    let f = std::fs::File::open(run_dir.join("games.jsonl.gz")).ok()?;
    let r = std::io::BufReader::new(flate2::read::GzDecoder::new(f));
    for line in std::io::BufRead::lines(r).map_while(Result::ok) {
        let v: serde_json::Value = serde_json::from_str(&line).ok()?;
        if v["index"].as_u64() == Some(game as u64) {
            return v["final_hash"].as_str().map(String::from);
        }
    }
    None
}
