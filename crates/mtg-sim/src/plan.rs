//! Plan Profile v1: a per-deck, editable description of what the deck wants to do, generated
//! from tags and card definitions (no LLM). The pilot reads it at run time.
use mtg_engine::behavior::{CardDef, Keyword};
use mtg_engine::DefIdx;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PLAN_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MulliganRules {
    pub min_lands: u32,
    pub max_lands: u32,
    /// Keep any hand with at least one land after this many mulligans.
    pub keep_any_after: u32,
    /// Require at least one spell with mana value <= this (or a ramp piece) in the hand.
    pub need_play_by_mv: u32,
    #[serde(default)]
    pub must_have_any_of: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ManaSummary {
    pub lands: u32,
    pub ramp_pieces: u32,
    pub average_mv_nonland: f64,
    pub pips: BTreeMap<String, u32>,
    pub sources: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanProfile {
    pub version: u32,
    /// Marked "generated" until a user edits and saves it.
    pub generated_by: String,
    pub deck_id: String,
    pub deck_name: String,
    pub commanders: Vec<String>,
    /// Archetype guesses with scores 0..1, highest first.
    pub archetypes: Vec<(String, f64)>,
    pub commander_role: String,
    pub key_engines: Vec<String>,
    pub win_conditions: Vec<String>,
    pub mana: ManaSummary,
    pub mulligan: MulliganRules,
    /// Cast-priority bonus by card name (higher = cast earlier).
    pub card_priorities: BTreeMap<String, i32>,
    /// Cards to hold for reactive use instead of casting proactively.
    pub hold_up: Vec<String>,
    /// Evidence lines explaining the generated fields.
    pub evidence: Vec<String>,
    #[serde(default)]
    pub user_edited: bool,
    /// Use the tag brain (secondary tag-based play intelligence).
    #[serde(default = "yes")]
    pub tag_brain: bool,
    /// How strongly the tag brain adjusts decisions on cards the pilot understands (0-1).
    #[serde(default = "assist")]
    pub tag_brain_assist: f64,
    /// Strength of game-phase adjustments (early/mid/late value of each card type; 0 = off).
    #[serde(default = "one")]
    pub phase_weight: f64,
    /// Use learned knowledge (learned rules and learned phase values) if present.
    #[serde(default = "yes")]
    pub use_learned: bool,
    /// Use the learned ranker (when to deviate from the heuristic's top play), if present.
    #[serde(default = "yes")]
    pub use_ranker: bool,
    /// Look-ahead search on close calls (slow; off by default).
    #[serde(default)]
    pub search: SearchSettings,
    /// A ranker tuned on this deck (stored in the plan so runs replay exactly).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ranker: Option<crate::ranker::Ranker>,
}

/// Settings for look-ahead search on close calls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchSettings {
    pub enabled: bool,
    /// Candidates whose heuristic score is within this margin of the best are searched.
    pub margin: f64,
    pub candidates: usize,
    /// Determinized play-outs per candidate (the library is reshuffled each time).
    pub determinizations: usize,
    /// At most this many searched decisions per game.
    pub max_per_game: usize,
}

impl Default for SearchSettings {
    fn default() -> Self {
        SearchSettings {
            enabled: false,
            margin: 6.0,
            candidates: 4,
            determinizations: 3,
            max_per_game: 40,
        }
    }
}

fn yes() -> bool {
    true
}
fn assist() -> f64 {
    0.3
}
fn one() -> f64 {
    1.0
}

fn has(d: &CardDef, t: &str) -> bool {
    d.tags.iter().any(|x| x == t)
}

pub fn generate(
    deck_id: &str,
    deck_name: &str,
    defs: &[CardDef],
    commanders: &[DefIdx],
    library: &[DefIdx],
) -> PlanProfile {
    let all: Vec<&CardDef> = library.iter().map(|&i| &defs[i as usize]).collect();
    let cmd: Vec<&CardDef> = commanders.iter().map(|&i| &defs[i as usize]).collect();
    let n = all.len().max(1) as f64;
    let count = |t: &str| all.iter().filter(|d| has(d, t)).count() as f64;
    let lands = all
        .iter()
        .filter(|d| d.front().type_line.has(mtg_cards::CardType::Land))
        .count() as u32;
    let nonland: Vec<&&CardDef> = all
        .iter()
        .filter(|d| !d.front().type_line.has(mtg_cards::CardType::Land))
        .collect();
    let avg_mv = nonland
        .iter()
        .map(|d| d.front().mana_cost.mana_value() as f64)
        .sum::<f64>()
        / nonland.len().max(1) as f64;
    let mut pips: BTreeMap<String, u32> = BTreeMap::new();
    let mut sources: BTreeMap<String, u32> = BTreeMap::new();
    for d in all.iter().chain(cmd.iter()) {
        for c in mtg_cards::Color::ALL {
            let p = d.front().mana_cost.pips(c);
            if p > 0 {
                *pips.entry(c.letter().to_string()).or_default() += p;
            }
        }
    }
    for d in &all {
        let f = d.front();
        let mut cols = std::collections::BTreeSet::new();
        for m in &f.mana_abilities {
            match &m.prod {
                mtg_engine::behavior::ManaProd::Fixed(v) => v.iter().for_each(|t| {
                    cols.insert(format!("{t:?}"));
                }),
                mtg_engine::behavior::ManaProd::OneOf(s) => s.iter().for_each(|t| {
                    cols.insert(format!("{t:?}"));
                }),
                _ => {
                    for c in ["W", "U", "B", "R", "G"] {
                        cols.insert(c.to_string());
                    }
                }
            }
        }
        for c in cols {
            *sources.entry(c).or_default() += 1;
        }
    }
    // Archetype scores from tag densities (heuristic; see evidence).
    let artifacts = count("artifact") / n;
    let creatures = count("creature") / n;
    let tokens = count("token_maker") / n;
    let spells = nonland
        .iter()
        .filter(|d| {
            d.front().type_line.has(mtg_cards::CardType::Instant)
                || d.front().type_line.has(mtg_cards::CardType::Sorcery)
        })
        .count() as f64
        / n;
    let interaction = (count("removal") + count("counterspell") + count("sweeper")) / n;
    let stax = count("stax") / n;
    let reanimate = count("reanimation") / n;
    let equipment = all
        .iter()
        .filter(|d| d.front().type_line.has_sub("Equipment") || d.front().type_line.has_sub("Aura"))
        .count() as f64
        / n;
    let mut arch = vec![
        ("artifacts".to_string(), (artifacts / 0.35).min(1.0)),
        ("tokens".to_string(), (tokens / 0.12).min(1.0)),
        ("spellslinger".to_string(), (spells / 0.35).min(1.0)),
        ("control".to_string(), (interaction / 0.2).min(1.0)),
        (
            "aggro/midrange creatures".to_string(),
            (creatures / 0.4).min(1.0),
        ),
        ("stax".to_string(), (stax / 0.1).min(1.0)),
        ("reanimator".to_string(), (reanimate / 0.06).min(1.0)),
        ("voltron".to_string(), (equipment / 0.12).min(1.0)),
    ];
    arch.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(&b.0)));
    arch.truncate(3);
    let commander_role = if cmd
        .iter()
        .any(|c| c.front().power.unwrap_or(0) >= 5 || c.front().keywords.has(Keyword::DoubleStrike))
        && equipment > 0.06
    {
        "voltron threat"
    } else if cmd.iter().any(|c| {
        !c.front().triggers.is_empty()
            || !c.front().cost_reductions.is_empty()
            || c.front()
                .mana_abilities
                .iter()
                .any(|m| m.tap_others.is_some())
    }) {
        "engine"
    } else if cmd.iter().any(|c| has(c, "win_con_candidate")) {
        "win condition"
    } else {
        "value / unknown (edit me)"
    };
    let key_engines: Vec<String> = all
        .iter()
        .chain(cmd.iter())
        .filter(|d| {
            has(d, "cost_reducer")
                || (!d.front().triggers.is_empty() && (has(d, "token_maker") || has(d, "draw")))
                || d.front()
                    .mana_abilities
                    .iter()
                    .any(|m| m.tap_others.is_some())
        })
        .map(|d| d.name.clone())
        .collect();
    let mut win_conditions = vec!["combat damage".to_string()];
    if cmd.iter().any(|c| c.front().power.unwrap_or(0) >= 4) {
        win_conditions.push("commander damage".into());
    }
    if count("win_con_candidate") > 0.0 {
        let names: Vec<String> = all
            .iter()
            .filter(|d| has(d, "win_con_candidate"))
            .map(|d| d.name.clone())
            .take(6)
            .collect();
        win_conditions.push(format!("candidates: {}", names.join(", ")));
    }
    let mut priorities = BTreeMap::new();
    for d in all.iter().chain(cmd.iter()) {
        let mut p = 0;
        if has(d, "ramp") || has(d, "land_ramp") {
            p += 4;
        }
        if has(d, "cost_reducer") {
            p += 3;
        }
        if key_engines.contains(&d.name) {
            p += 3;
        }
        if has(d, "draw") {
            p += 1;
        }
        if p != 0 {
            priorities.insert(d.name.clone(), p);
        }
    }
    let hold_up: Vec<String> = all
        .iter()
        .filter(|d| {
            has(d, "counterspell")
                || (has(d, "protection") && d.front().type_line.has(mtg_cards::CardType::Instant))
        })
        .map(|d| d.name.clone())
        .collect();
    let ramp = (count("ramp") + count("land_ramp")) as u32;
    let (min_lands, max_lands) = if lands >= 38 {
        (3, 5)
    } else if lands <= 31 {
        (2, 4)
    } else {
        (2, 5)
    };
    let evidence = vec![
        format!("{lands} lands, {ramp} ramp pieces, average nonland mana value {avg_mv:.2}"),
        format!("tag densities: artifacts {:.0}%, creatures {:.0}%, token makers {:.0}%, instants/sorceries {:.0}%, interaction {:.0}%", artifacts * 100.0, creatures * 100.0, tokens * 100.0, spells * 100.0, interaction * 100.0),
        format!("mulligan land range {min_lands}-{max_lands} from land count {lands}"),
        "archetype scores are tag-density heuristics (tags-v1), not a classifier trained on data".into(),
    ];
    PlanProfile {
        version: PLAN_VERSION,
        generated_by: "plan-v1 (generated from tags; review and edit)".into(),
        deck_id: deck_id.into(),
        deck_name: deck_name.into(),
        commanders: cmd.iter().map(|c| c.name.clone()).collect(),
        archetypes: arch,
        commander_role: commander_role.into(),
        key_engines,
        win_conditions,
        mana: ManaSummary {
            lands,
            ramp_pieces: ramp,
            average_mv_nonland: (avg_mv * 100.0).round() / 100.0,
            pips,
            sources,
        },
        mulligan: MulliganRules {
            min_lands,
            max_lands,
            keep_any_after: 2,
            need_play_by_mv: 3,
            must_have_any_of: vec![],
        },
        card_priorities: priorities,
        hold_up,
        evidence,
        user_edited: false,
        tag_brain: true,
        tag_brain_assist: 0.3,
        phase_weight: 1.0,
        use_learned: true,
        use_ranker: true,
        search: SearchSettings::default(),
        ranker: None,
    }
}
