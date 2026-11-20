//! Running single games with pilots.
use crate::pilot::{Pilot, PilotContext};
use mtg_engine::events::Event;
use mtg_engine::{GameConfig, GameResult, GameState, PlayerSetup};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameRecord {
    pub seed: u64,
    pub result: GameResult,
    pub final_hash: String,
    pub actions: usize,
    #[serde(skip)]
    pub events: Vec<Event>,
    pub action_log: Vec<(u8, mtg_engine::Action)>,
    pub invariant_violations: Vec<String>,
    pub warnings: Vec<String>,
}

pub struct RunOptions {
    /// Check invariants after every action (slow; used by fuzz tests).
    pub check_invariants: bool,
}

/// Play a game to completion. `pilots[p]` decides for player p (dummies never decide).
pub fn play(
    config: GameConfig,
    defs: Arc<Vec<mtg_engine::CardDef>>,
    setups: Vec<PlayerSetup>,
    pilots: &mut [Box<dyn Pilot>],
    opts: &RunOptions,
) -> GameRecord {
    let seed = config.seed;
    let mut st = GameState::new(config, defs.clone(), setups);
    let mut violations = vec![];
    if opts.check_invariants {
        violations.extend(
            st.check_invariants()
                .into_iter()
                .map(|v| format!("at start: {v}")),
        );
    }
    while !st.is_over() {
        let p = st.pending.player().expect("pending decision has a player");
        let actions = st.legal_actions();
        assert!(!actions.is_empty(), "no legal actions for {:?}", st.pending);
        let view = st.view_for(p);
        // Use the game's definitions: token definitions are appended at game start.
        let gdefs = st.defs.clone();
        let choice = pilots[p as usize].choose_in(
            &st,
            &PilotContext {
                view: &view,
                defs: &gdefs,
                actions: &actions,
            },
        );
        if let Some(r) = choice.reason.clone() {
            st.annotate(p, r);
        }
        let a = actions[choice.index].clone();
        st.apply_unchecked(p, a.clone());
        if opts.check_invariants {
            for v in st.check_invariants() {
                if violations.len() < 20 {
                    violations.push(format!(
                        "after action {} {:?} (turn {}, {:?}): {v}",
                        st.total_actions, a, st.turn.number, st.turn.step
                    ));
                }
            }
        }
    }
    GameRecord {
        seed,
        result: st.result.clone().unwrap(),
        final_hash: st.state_hash(),
        actions: st.action_log.len(),
        events: std::mem::take(&mut st.events),
        action_log: st.action_log.clone(),
        invariant_violations: violations,
        warnings: st.warnings.clone(),
    }
}

/// Re-run a game from its seed and action log; returns the final state.
pub fn replay(
    config: GameConfig,
    defs: Arc<Vec<mtg_engine::CardDef>>,
    setups: Vec<PlayerSetup>,
    log: &[(u8, mtg_engine::Action)],
) -> GameState {
    let mut st = GameState::new(config, defs, setups);
    for (p, a) in log {
        assert_eq!(st.pending.player(), Some(*p), "replay diverged");
        st.apply_unchecked(*p, a.clone());
    }
    st
}
