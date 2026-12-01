//! Goldfish scenario: the deck under test against passive dummy opponents. Runs a game with a
//! pilot, samples the board each turn and extracts a per-game summary from the event stream.
use crate::pilot::{Pilot, PilotContext};
use mtg_cards::CardType;
use mtg_engine::events::{Event, EventKind};
use mtg_engine::{
    Action, GameConfig, GameOutcome, GameState, Pending, PlayerKind, PlayerSetup, Step, Zone,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GoldfishScenario {
    /// Number of passive opponents.
    pub opponents: usize,
    pub opponent_life: i32,
    /// Maximum turns for the deck under test.
    pub turn_limit: u32,
    pub free_mulligan: bool,
    /// Scripted disruption by the opponents (None = pure goldfish).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disruption: Option<crate::opponents::DisruptionModel>,
}

impl Default for GoldfishScenario {
    fn default() -> Self {
        GoldfishScenario {
            opponents: 3,
            opponent_life: 40,
            turn_limit: 20,
            free_mulligan: true,
            disruption: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TurnSample {
    pub turn: u32,
    pub lands: u32,
    pub mana: u32,
    pub hand: u32,
    pub artifacts: u32,
    pub creatures: u32,
    pub power: i32,
    /// Distinct nonland cards in hand that can be cast now.
    pub castable: u32,
    /// Nonland cards in hand that could be paid with generic mana of the same amount but not
    /// with the colors actually available (color screw).
    pub blocked: u32,
    /// Nonland cards in hand that are affordable but have no legal targets or timing.
    pub no_targets: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GameSummary {
    pub index: usize,
    pub seed: u64,
    /// kill | loss | turn_limit | cap
    pub outcome: String,
    pub kill_turn: Option<u32>,
    pub first_kill_turn: Option<u32>,
    pub turns: u32,
    pub mulligans: u32,
    pub opening_lands: u32,
    pub commander_cast_turn: Option<u32>,
    pub samples: Vec<TurnSample>,
    pub land_drops: Vec<bool>,
    pub mana_spent: Vec<u32>,
    pub damage: Vec<i32>,
    /// First turn each card was seen (0 = opening hand).
    pub seen: BTreeMap<String, u32>,
    pub first_cast: BTreeMap<String, u32>,
    pub casts: BTreeMap<String, u32>,
    pub plays_by_card: BTreeMap<String, u32>,
    pub failure: Option<String>,
    /// Disruption applied by scripted opponents: (turn, description).
    #[serde(default)]
    pub disruption: Vec<(u32, String)>,
    #[serde(default)]
    pub commander_removed: u32,
    /// Turns between a commander removal and its next cast.
    #[serde(default)]
    pub commander_recovery: Vec<u32>,
    pub actions: usize,
    pub final_hash: String,
    pub warnings: Vec<String>,
    pub action_log: Vec<(u8, Action)>,
    #[serde(skip)]
    pub events: Vec<Event>,
}

pub fn setups(commanders: &[u32], library: &[u32], sc: &GoldfishScenario) -> Vec<PlayerSetup> {
    let mut v = vec![PlayerSetup {
        name: "You".into(),
        kind: PlayerKind::Active,
        commanders: commanders.to_vec(),
        library: library.to_vec(),
    }];
    for i in 0..sc.opponents {
        v.push(PlayerSetup {
            name: format!("Opponent {}", i + 1),
            kind: PlayerKind::Dummy,
            commanders: vec![],
            library: vec![],
        });
    }
    v
}

pub fn config(seed: u64, sc: &GoldfishScenario, record_events: bool) -> GameConfig {
    GameConfig {
        seed,
        starting_life: sc.opponent_life,
        max_turns: sc.turn_limit,
        free_first_mulligan: sc.free_mulligan,
        record_events,
        ..Default::default()
    }
}

fn sample(st: &GameState, actions: &[Action]) -> TurnSample {
    let me = 0u8;
    let mut s = TurnSample {
        turn: st.player(me).turns_taken,
        ..Default::default()
    };
    for id in st.battlefield_of(me) {
        let tl = &st.face_of(id).type_line;
        if tl.has(CardType::Land) {
            s.lands += 1;
        }
        if tl.has(CardType::Artifact) {
            s.artifacts += 1;
        }
        if tl.has(CardType::Creature) {
            s.creatures += 1;
            s.power += st.chars(id).power.max(0);
        }
    }
    s.mana = st.mana_available(me);
    s.hand = st.hand(me).len() as u32;
    let castable: std::collections::BTreeSet<_> = actions
        .iter()
        .filter_map(|a| {
            if let Action::Cast { card, .. } = a {
                Some(*card)
            } else {
                None
            }
        })
        .collect();
    s.castable = castable
        .iter()
        .filter(|c| st.obj(**c).zone == Zone::Hand(me))
        .count() as u32;
    for &c in st.hand(me) {
        let f = st.face_of(c);
        if f.type_line.has(CardType::Land) || castable.contains(&c) {
            continue;
        }
        if !f.mana_cost.exists || f.mana_cost.x_count() > 0 {
            continue;
        }
        let cost = st.spell_cost(me, c, 0, 0);
        let mv = cost.mana_value();
        if mv > s.mana {
            continue;
        }
        let colored_ok = st.find_payment(me, &cost).is_some();
        let generic_ok = st
            .find_payment(me, &mtg_cards::ManaCost::generic(mv))
            .is_some();
        if !colored_ok && generic_ok {
            s.blocked += 1;
        } else if colored_ok {
            s.no_targets += 1;
        }
    }
    s
}

/// Set MTG_CHECK_INVARIANTS=1 to check engine invariants after every action (slow).
fn check_invariants() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("MTG_CHECK_INVARIANTS")
            .map(|v| v == "1")
            .unwrap_or(false)
    })
}

/// Play one goldfish game and summarize it.
pub fn play_game(
    index: usize,
    seed: u64,
    defs: Arc<Vec<mtg_engine::CardDef>>,
    commanders: &[u32],
    library: &[u32],
    sc: &GoldfishScenario,
    pilot: &mut dyn Pilot,
    keep_events: bool,
) -> GameSummary {
    let mut st = GameState::new(
        config(seed, sc, true),
        defs.clone(),
        setups(commanders, library, sc),
    );
    let mut samples: Vec<TurnSample> = vec![];
    let mut sampled_turn = 0;
    let mut disruptor = sc
        .disruption
        .clone()
        .map(|m| crate::opponents::Disruptor::new(m, seed));
    while !st.is_over() {
        if let Some(d) = disruptor.as_mut() {
            d.act(&mut st);
            if st.is_over() {
                break;
            }
        }
        let p = st.pending.player().expect("decision");
        let actions = st.legal_actions();
        if p == 0
            && st.turn.step == Step::Main1
            && matches!(st.pending, Pending::Priority { .. })
            && st.turn.active == 0
            && st.player(0).turns_taken != sampled_turn
            && st.zones.stack.is_empty()
        {
            sampled_turn = st.player(0).turns_taken;
            samples.push(sample(&st, &actions));
        }
        let view = st.view_for(p);
        let gdefs = st.defs.clone();
        let c = pilot.choose_in(
            &st,
            &PilotContext {
                view: &view,
                defs: &gdefs,
                actions: &actions,
            },
        );
        if let Some(r) = c.reason {
            st.annotate(p, r);
        }
        st.apply_unchecked(p, actions[c.index].clone());
        if check_invariants() {
            let v = st.check_invariants();
            assert!(
                v.is_empty(),
                "invariant violation (game {index}, seed {seed}, turn {}): {v:?}",
                st.turn.number
            );
        }
    }
    let mut g = summarize(index, seed, &st, samples, keep_events);
    if let Some(d) = disruptor {
        g.disruption = d.log;
    }
    g
}

fn summarize(
    index: usize,
    seed: u64,
    st: &GameState,
    samples: Vec<TurnSample>,
    keep_events: bool,
) -> GameSummary {
    let res = st.result.clone().unwrap();
    let mut own_turn = 0u32;
    let mut seen = BTreeMap::new();
    let mut first_cast = BTreeMap::new();
    let mut casts: BTreeMap<String, u32> = BTreeMap::new();
    let mut plays: BTreeMap<String, u32> = BTreeMap::new();
    let mut land_drops: Vec<bool> = vec![];
    let mut mana_spent: Vec<u32> = vec![];
    let mut damage: Vec<i32> = vec![];
    let mut mulligans = 0;
    let mut opening_lands = 0;
    let mut cmd_turn = None;
    let mut first_kill = None;
    let cmd_names: Vec<String> = st
        .player(0)
        .commander_defs
        .iter()
        .map(|&d| st.defs[d as usize].name.clone())
        .collect();
    let mut commander_removed = 0;
    let mut removed_at: Option<u32> = None;
    let mut recovery = vec![];
    let land_names: std::collections::BTreeSet<String> = st
        .defs
        .iter()
        .filter(|d| d.front().type_line.has(CardType::Land))
        .map(|d| d.name.clone())
        .collect();
    for e in &st.events {
        match &e.kind {
            EventKind::TurnStart {
                player: 0,
                player_turn,
            } => {
                own_turn = *player_turn;
                land_drops.push(false);
                mana_spent.push(0);
                damage.push(0);
            }
            EventKind::Keep {
                player: 0,
                hand,
                mulligans: m,
            } => {
                mulligans = *m;
                for h in hand {
                    seen.entry(h.clone()).or_insert(0);
                    if land_names.contains(h) {
                        opening_lands += 1;
                    }
                }
            }
            EventKind::Draw {
                player: 0, name, ..
            } if own_turn > 0 => {
                seen.entry(name.clone()).or_insert(own_turn);
            }
            EventKind::LandPlayed {
                player: 0, name, ..
            } => {
                if let Some(l) = land_drops.last_mut() {
                    *l = true;
                }
                *plays.entry(name.clone()).or_default() += 1;
            }
            EventKind::SpellCast {
                player: 0,
                name,
                from,
                ..
            } => {
                first_cast.entry(name.clone()).or_insert(own_turn);
                *casts.entry(name.clone()).or_default() += 1;
                *plays.entry(name.clone()).or_default() += 1;
                if *from == Zone::Command && cmd_turn.is_none() {
                    cmd_turn = Some(own_turn);
                }
                if *from == Zone::Command {
                    if let Some(t) = removed_at.take() {
                        recovery.push(own_turn - t);
                    }
                }
            }
            EventKind::ManaPaid {
                player: 0,
                produced,
                ..
            } => {
                if let Some(m) = mana_spent.last_mut() {
                    *m += produced.len() as u32;
                }
            }
            EventKind::LifeChange { player, delta, .. } if *player != 0 && *delta < 0 => {
                if let Some(d) = damage.last_mut() {
                    *d += -delta;
                }
            }
            EventKind::PlayerLost { player, .. } if *player != 0 && first_kill.is_none() => {
                first_kill = Some(own_turn)
            }
            EventKind::External { action, target, .. }
                if (action == "destroy" || action == "exile") && cmd_names.contains(target) =>
            {
                commander_removed += 1;
                removed_at = Some(own_turn);
            }
            _ => {}
        }
    }
    let turns = res.turns_taken[0];
    let (outcome, kill_turn) = match &res.outcome {
        GameOutcome::Win { player: 0 } => ("kill".to_string(), Some(turns)),
        GameOutcome::Win { .. } => ("loss".to_string(), None),
        GameOutcome::Draw { reason } if reason.contains("cap") => ("cap".to_string(), None),
        GameOutcome::Draw { .. } => ("turn_limit".to_string(), None),
    };
    let failure = classify(&samples, &first_cast, kill_turn, &outcome, &st.warnings);
    GameSummary {
        index,
        seed,
        outcome,
        kill_turn,
        first_kill_turn: first_kill,
        turns,
        mulligans,
        opening_lands,
        commander_cast_turn: cmd_turn,
        samples,
        land_drops,
        mana_spent,
        damage,
        seen,
        first_cast,
        casts,
        plays_by_card: plays,
        failure,
        disruption: vec![],
        commander_removed,
        commander_recovery: recovery,
        actions: st.action_log.len(),
        final_hash: st.state_hash(),
        warnings: st.warnings.clone(),
        action_log: st.action_log.clone(),
        events: if keep_events {
            st.events.clone()
        } else {
            vec![]
        },
    }
}

/// Failure taxonomy v1: the first matching cause for a game (definitions in docs/metrics.md).
fn classify(
    samples: &[TurnSample],
    first_cast: &BTreeMap<String, u32>,
    _kill: Option<u32>,
    outcome: &str,
    warnings: &[String],
) -> Option<String> {
    if outcome == "cap" || !warnings.is_empty() {
        return Some("engine anomaly suspected".into());
    }
    let at = |t: u32| samples.iter().find(|s| s.turn == t);
    if at(4).map(|s| s.lands < 3).unwrap_or(false) {
        return Some("mana screw".into());
    }
    if samples
        .iter()
        .filter(|s| (2..=5).contains(&s.turn))
        .any(|s| s.blocked > 0 && s.castable == 0)
    {
        return Some("color screw".into());
    }
    if !first_cast.values().any(|&t| t <= 3) {
        return Some("no early plays".into());
    }
    if at(7).map(|s| s.lands >= 8 && s.hand <= 1).unwrap_or(false) {
        return Some("mana flood".into());
    }
    if outcome == "loss" {
        return Some("outraced or lost (opponent clock, decking or self-damage)".into());
    }
    Some("low damage output".into())
}
