//! Game phase assessment: is this the early game, the mid game or the end game?
//!
//! The phase is a continuous score from 0 (opening) to 2 (end game), built from four signals:
//! - turn: how many turns I have taken;
//! - development: my lands and mana;
//! - life: how far the lowest opponent (or I) has fallen from the starting life total;
//! - clock: how many turns my board needs to kill the weakest opponent.
//! Phases: early below 0.67, mid below 1.34, late from there. A short clock (I can kill within
//! two turns) or heavy pressure on me moves the game into the late phase directly.
//! The pilot uses the phase to scale how much each kind of card is worth now
//! (`data/phase-weights.json`): ramp is worth most early and little late, finishers the reverse.
use mtg_cards::CardType;
use mtg_engine::view::InfoSetView;
use mtg_engine::CardDef;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GamePhase {
    Early,
    Mid,
    Late,
}

impl GamePhase {
    pub fn name(self) -> &'static str {
        match self {
            GamePhase::Early => "early",
            GamePhase::Mid => "mid",
            GamePhase::Late => "late",
        }
    }
    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhaseAssessment {
    pub phase: GamePhase,
    /// 0 (opening) .. 2 (end game).
    pub score: f64,
    /// My board can kill the weakest opponent within two turns.
    pub closing: bool,
    /// I am under pressure: low life, or opponents' power can kill me within two turns.
    pub pressure: bool,
    /// Estimated turns for my board to kill the weakest opponent (99 = no clock).
    pub my_clock: f64,
    pub turn_c: f64,
    pub dev_c: f64,
    pub life_c: f64,
}

impl PhaseAssessment {
    pub fn describe(&self) -> String {
        let mut s = format!("{} game ({:.2})", self.phase.name(), self.score);
        if self.closing {
            s.push_str(", closing");
        }
        if self.pressure {
            s.push_str(", under pressure");
        }
        s
    }
}

fn clamp2(x: f64) -> f64 {
    x.clamp(0.0, 2.0)
}

/// Assess the game phase from the deciding player's point of view.
pub fn assess(view: &InfoSetView, defs: &[CardDef]) -> PhaseAssessment {
    let me = view.me;
    let me_p = &view.players[me as usize];
    let is = |o: &mtg_engine::view::ObjectView, ct: CardType| {
        defs[o.def as usize].front().type_line.has(ct)
    };
    let mine = || view.battlefield.iter().filter(move |o| o.controller == me);
    let lands = mine().filter(|o| is(o, CardType::Land)).count() as f64;
    let mana = (view.mana_available as f64).max(lands);
    let my_power: f64 = mine()
        .filter(|o| is(o, CardType::Creature))
        .map(|o| o.power.max(0) as f64)
        .sum();
    let opps: Vec<_> = view
        .players
        .iter()
        .filter(|p| p.id != me && !p.lost)
        .collect();
    let start_life = 40.0_f64
        .max(me_p.life as f64)
        .max(opps.iter().map(|p| p.life as f64).fold(0.0, f64::max));
    let min_opp_life = opps
        .iter()
        .map(|p| p.life as f64)
        .fold(f64::INFINITY, f64::min);
    let min_opp_life = if min_opp_life.is_finite() {
        min_opp_life
    } else {
        start_life
    };
    let opp_power_max: f64 = opps
        .iter()
        .map(|p| {
            view.battlefield
                .iter()
                .filter(|o| o.controller == p.id && is(o, CardType::Creature))
                .map(|o| o.power.max(0) as f64)
                .sum::<f64>()
        })
        .fold(0.0, f64::max);

    // Signals, each on 0..2.
    let turn_c = clamp2((me_p.turns_taken as f64 - 1.0) / 4.5); // turn 1 -> 0, ~5.5 -> 1, ~10 -> 2
    let dev_c = clamp2((mana.max(lands) - 2.0) / 3.0); // 2 mana -> 0, 5 -> 1, 8 -> 2
    let lost_frac = ((start_life - min_opp_life) / start_life)
        .max((start_life - me_p.life as f64) / start_life);
    let life_c = clamp2(lost_frac * 3.0); // a third of the life gone -> 1, two thirds -> 2
    let my_clock = if my_power > 0.0 {
        (min_opp_life / my_power).ceil()
    } else {
        99.0
    };
    let closing = my_clock <= 2.0;
    let pressure =
        me_p.life <= 12 || (opp_power_max > 0.0 && (me_p.life as f64 / opp_power_max) <= 2.0);

    let mut score = 0.40 * turn_c + 0.35 * dev_c + 0.25 * life_c;
    if closing || pressure {
        score = score.max(1.5);
    } else if my_clock <= 4.0 {
        score = score.max(1.0);
    }
    let phase = if score < 0.67 {
        GamePhase::Early
    } else if score < 1.34 {
        GamePhase::Mid
    } else {
        GamePhase::Late
    };
    PhaseAssessment {
        phase,
        score,
        closing,
        pressure,
        my_clock,
        turn_c,
        dev_c,
        life_c,
    }
}

/// Per-tag values by phase: how much a card with the tag is worth now, in tag-brain units.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhaseWeights {
    pub version: String,
    /// tag -> [early, mid, late]
    pub weights: BTreeMap<String, [f64; 3]>,
    /// Extra value for tags when I am closing out the game / under pressure.
    #[serde(default)]
    pub closing: BTreeMap<String, f64>,
    #[serde(default)]
    pub pressure: BTreeMap<String, f64>,
}

impl PhaseWeights {
    /// The bundled table only (no learned values).
    pub fn load_base() -> PhaseWeights {
        serde_json::from_str(include_str!("../../../data/phase-weights.json"))
            .expect("data/phase-weights.json parses")
    }

    pub fn load_default() -> PhaseWeights {
        let mut w: PhaseWeights =
            serde_json::from_str(include_str!("../../../data/phase-weights.json"))
                .expect("data/phase-weights.json parses");
        // Learned per-phase values (from `mtg learn`), if present, are added on top.
        let learned = mtg_cards::data_dir().join("learned-phase-weights.json");
        if let Ok(text) = std::fs::read_to_string(learned) {
            if let Ok(l) = serde_json::from_str::<PhaseWeights>(&text) {
                for (t, v) in l.weights {
                    let e = w.weights.entry(t).or_insert([0.0; 3]);
                    for i in 0..3 {
                        e[i] += v[i];
                    }
                }
                w.version = format!("{}+{}", w.version, l.version);
            }
        }
        w
    }

    /// Value of a card with these tags at this phase. The value is interpolated between phase
    /// columns using the continuous phase score. Returns (total, contributing tags).
    pub fn value(&self, tags: &BTreeSet<String>, a: &PhaseAssessment) -> (f64, Vec<(String, f64)>) {
        let s = a.score.clamp(0.0, 2.0);
        let (lo, hi, f) = if s <= 1.0 { (0, 1, s) } else { (1, 2, s - 1.0) };
        let mut parts = vec![];
        for t in tags {
            let mut v = 0.0;
            if let Some(w) = self.weights.get(t) {
                v += w[lo] * (1.0 - f) + w[hi] * f;
            }
            if a.closing {
                v += self.closing.get(t).copied().unwrap_or(0.0);
            }
            if a.pressure {
                v += self.pressure.get(t).copied().unwrap_or(0.0);
            }
            if v.abs() > 1e-9 {
                parts.push((t.clone(), v));
            }
        }
        // Many overlapping tags (ramp + mana_rock + mana_source) describe one function: count the
        // strongest positive and strongest negative fully and the rest at a third.
        parts.sort_by(|a, b| {
            b.1.abs()
                .partial_cmp(&a.1.abs())
                .unwrap()
                .then(a.0.cmp(&b.0))
        });
        let (mut pos_seen, mut neg_seen, mut total) = (false, false, 0.0);
        for (_, v) in &parts {
            let first = if *v > 0.0 {
                !std::mem::replace(&mut pos_seen, true)
            } else {
                !std::mem::replace(&mut neg_seen, true)
            };
            total += if first { *v } else { *v / 3.0 };
        }
        (total.clamp(-10.0, 10.0), parts)
    }

    pub fn fingerprint(&self) -> String {
        use sha2::Digest;
        let h = sha2::Sha256::digest(serde_json::to_vec(self).unwrap_or_default());
        mtg_cards::scryfall::hex16(&h)[..8].to_string()
    }
}
