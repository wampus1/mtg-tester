//! Scripted archetype opponents (spec 8): parameterized disruption applied to the deck under
//! test by the passive opponents. Presets are data (data/opponent-presets.json) with documented
//! provenance; every value is printed in reports.
use mtg_cards::CardType;
use mtg_engine::{GameState, Pending, Step, Zone};
use rand::Rng;
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisruptionModel {
    pub preset: String,
    pub bracket: u8,
    /// Spot removal spells across the table, used at the end of the deck's turns.
    pub removal: u32,
    pub removal_from_turn: u32,
    pub removal_chance: f64,
    /// Target the commander whenever it is on the battlefield.
    pub commander_first: bool,
    /// Removal exiles instead of destroying.
    pub exile: bool,
    pub sweepers: u32,
    pub sweeper_from_turn: u32,
    pub sweeper_min_creatures: u32,
    pub sweeper_chance: f64,
    /// Counterspells across the table.
    pub counters: u32,
    pub counter_min_mv: u32,
    pub counter_chance: f64,
    /// From this turn, the table deals `clock_per_turn` damage to the deck at its upkeep.
    pub clock_from_turn: u32,
    pub clock_per_turn: i32,
    /// Chump blocks per combat against the biggest non-trampling attacker.
    #[serde(default)]
    pub chump_blocks: u32,
}

#[derive(Deserialize)]
struct PresetFile {
    provenance: String,
    presets: std::collections::BTreeMap<String, serde_json::Value>,
}

pub fn preset(name: &str) -> anyhow::Result<(DisruptionModel, String)> {
    let f: PresetFile = serde_json::from_str(include_str!("../../../data/opponent-presets.json"))?;
    let mut v = f.presets.get(name).cloned().ok_or_else(|| {
        anyhow::anyhow!(
            "unknown opponent preset '{name}' (available: {})",
            f.presets.keys().cloned().collect::<Vec<_>>().join(", ")
        )
    })?;
    v["preset"] = name.into();
    Ok((serde_json::from_value(v)?, f.provenance))
}

/// Per-game state of the model.
#[derive(Clone)]
pub struct Disruptor {
    pub m: DisruptionModel,
    rng: ChaCha8Rng,
    removal_left: u32,
    sweepers_left: u32,
    counters_left: u32,
    acted_turn: u32,
    clocked_turn: u32,
    chumped_turn: u32,
    seen_stack: Vec<mtg_engine::ObjectId>,
    pub log: Vec<(u32, String)>,
}

impl Disruptor {
    pub fn new(m: DisruptionModel, game_seed: u64) -> Self {
        Disruptor {
            rng: mtg_engine::rng::stream_rng(game_seed, "opponent-model"),
            removal_left: m.removal,
            sweepers_left: m.sweepers,
            counters_left: m.counters,
            acted_turn: 0,
            clocked_turn: 0,
            chumped_turn: 0,
            seen_stack: vec![],
            log: vec![],
            m,
        }
    }

    fn actor(st: &GameState) -> u8 {
        st.seats
            .iter()
            .copied()
            .find(|&p| p != 0 && st.alive(p))
            .unwrap_or(1)
    }

    /// Threat score of a permanent of the deck under test.
    fn threat(st: &GameState, id: mtg_engine::ObjectId, commander_first: bool) -> i32 {
        let o = st.obj(id);
        let d = st.def_of(id);
        let f = st.face_of(id);
        if f.type_line.has(CardType::Land) {
            return i32::MIN;
        }
        let mut s = f.mana_cost.mana_value() as i32;
        if f.type_line.has(CardType::Creature) {
            s += st.chars(id).power * 2;
        }
        if d.tags
            .iter()
            .any(|t| t == "cost_reducer" || t == "token_maker" || t == "draw")
            || !f.triggers.is_empty()
        {
            s += 4;
        }
        if o.commander.is_some() && commander_first {
            s += 1000;
        }
        s
    }

    /// Called before each decision. Applies disruption when its hook point is reached.
    pub fn act(&mut self, st: &mut GameState) {
        if st.is_over()
            || !matches!(st.pending, Pending::Priority { player: 0 })
            || st.turn.active != 0
        {
            return;
        }
        let turn = st.player(0).turns_taken;
        let actor = Self::actor(st);
        let mut changed = false;
        // Counterspells: respond to a new spell of the deck under test.
        if let Some(top) = st.stack_objects().last() {
            if !self.seen_stack.contains(&top) {
                self.seen_stack.push(top);
                let mv = st.face_of(top).mana_cost.mana_value() + st.obj(top).x;
                if self.counters_left > 0
                    && st.obj(top).controller == 0
                    && mv >= self.m.counter_min_mv
                    && self.rng.gen_bool(self.m.counter_chance.clamp(0.0, 1.0))
                {
                    let name = st.name(top);
                    if st.external_counter(actor, top) {
                        self.counters_left -= 1;
                        self.log.push((turn, format!("countered {name}")));
                        changed = true;
                    }
                }
            }
        }
        // Chump blocks: once per combat, after attackers are declared.
        if st.turn.step == Step::DeclareBlockers
            && self.chumped_turn != turn
            && self.m.chump_blocks > 0
        {
            self.chumped_turn = turn;
            for _ in 0..self.m.chump_blocks {
                let target = st.combat.as_ref().and_then(|c| {
                    c.attackers
                        .iter()
                        .filter(|a| {
                            !a.blocked && !st.has_kw(a.id, mtg_engine::behavior::Keyword::Trample)
                        })
                        .max_by_key(|a| (st.chars(a.id).power, a.id))
                        .map(|a| a.id)
                });
                if let Some(t) = target {
                    let name = st.name(t);
                    if st.external_chump(actor, t) {
                        self.log.push((turn, format!("chump-blocked {name}")));
                        changed = true;
                    }
                }
            }
        }
        // Clock: at the deck's upkeep.
        if st.turn.step == Step::Upkeep
            && turn >= self.m.clock_from_turn
            && self.clocked_turn != turn
            && self.m.clock_per_turn > 0
        {
            self.clocked_turn = turn;
            st.external_life_loss(actor, 0, self.m.clock_per_turn);
            changed = true;
        }
        // Removal and sweepers: at the deck's end step, once per turn.
        if st.turn.step == Step::End && st.zones.stack.is_empty() && self.acted_turn != turn {
            self.acted_turn = turn;
            let creatures: Vec<_> = st
                .battlefield_of(0)
                .filter(|&id| st.is_creature(id))
                .collect();
            if self.sweepers_left > 0
                && turn >= self.m.sweeper_from_turn
                && creatures.len() as u32 >= self.m.sweeper_min_creatures
                && self.rng.gen_bool(self.m.sweeper_chance.clamp(0.0, 1.0))
            {
                self.sweepers_left -= 1;
                let mut killed = 0;
                // Sweepers hit every creature (including the opponents', who have none here).
                for id in st.zones.battlefield.clone() {
                    if st.try_obj(id).is_some()
                        && st.is_creature(id)
                        && st.external_remove(actor, id, false)
                    {
                        killed += 1;
                    }
                }
                self.log
                    .push((turn, format!("sweeper destroyed {killed} creatures")));
                changed = true;
            } else if self.removal_left > 0
                && turn >= self.m.removal_from_turn
                && self.rng.gen_bool(self.m.removal_chance.clamp(0.0, 1.0))
            {
                let target = st
                    .battlefield_of(0)
                    .filter(|&id| st.obj(id).zone == Zone::Battlefield)
                    .max_by_key(|&id| (Self::threat(st, id, self.m.commander_first), id));
                if let Some(t) = target {
                    if Self::threat(st, t, self.m.commander_first) > 0 {
                        let name = st.name(t);
                        let is_cmd = st.obj(t).commander.is_some();
                        if st.external_remove(actor, t, self.m.exile) {
                            self.removal_left -= 1;
                            self.log.push((
                                turn,
                                format!(
                                    "{} {name}{}",
                                    if self.m.exile { "exiled" } else { "destroyed" },
                                    if is_cmd { " (commander)" } else { "" }
                                ),
                            ));
                            changed = true;
                        }
                    }
                }
            }
        }
        if changed {
            st.resettle();
        }
    }
}
