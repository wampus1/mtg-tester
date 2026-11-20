//! Helpers for building games from synthetic cards in tests and scenario files.
use crate::behavior::{compile, CardDef};
use crate::state::*;
use crate::Action;
use std::sync::Arc;

/// Build a canonical card from Scryfall-like fields via the real Scryfall parser.
pub fn card(
    name: &str,
    cost: &str,
    type_line: &str,
    text: &str,
    pt: Option<(&str, &str)>,
) -> mtg_cards::Card {
    let mut v = serde_json::json!({
        "oracle_id": format!("test-{}", name.to_lowercase().replace(' ', "-")),
        "name": name,
        "layout": "normal",
        "mana_cost": cost,
        "type_line": type_line,
        "oracle_text": text,
        "cmc": mtg_cards::ManaCost::parse(cost).map(|c| c.mana_value()).unwrap_or(0) as f64,
        "colors": mtg_cards::ManaCost::parse(cost).map(|c| c.colors().iter().map(|c| c.letter().to_string()).collect::<Vec<_>>()).unwrap_or_default(),
        "color_identity": mtg_cards::ManaCost::parse(cost).map(|c| c.colors().iter().map(|c| c.letter().to_string()).collect::<Vec<_>>()).unwrap_or_default(),
        "keywords": [],
        "legalities": {"commander": "legal"},
        "set": "tst",
        "collector_number": "1",
    });
    if let Some((p, t)) = pt {
        v["power"] = p.into();
        v["toughness"] = t.into();
    }
    mtg_cards::scryfall::parse_card(&v).unwrap()
}

pub fn basic(land: &str) -> mtg_cards::Card {
    let ci = match land {
        "Plains" => "W",
        "Island" => "U",
        "Swamp" => "B",
        "Mountain" => "R",
        _ => "G",
    };
    let mut c = card(land, "", &format!("Basic Land — {land}"), "", None);
    c.color_identity = mtg_cards::Colors::from_letters(&[ci]);
    c
}

/// A set of compiled definitions addressed by name.
pub struct Defs {
    pub defs: Arc<Vec<CardDef>>,
}

impl Defs {
    pub fn new(cards: Vec<mtg_cards::Card>) -> Defs {
        Defs {
            defs: Arc::new(cards.iter().map(compile).collect()),
        }
    }
    pub fn idx(&self, name: &str) -> DefIdx {
        self.defs
            .iter()
            .position(|d| d.name == name)
            .unwrap_or_else(|| panic!("no def {name}")) as DefIdx
    }
    pub fn many(&self, name: &str, n: usize) -> Vec<DefIdx> {
        vec![self.idx(name); n]
    }
}

/// One deck-under-test seat plus `dummies` goldfish opponents.
pub fn goldfish(
    defs: &Defs,
    commanders: &[&str],
    library: Vec<DefIdx>,
    dummies: usize,
    config: GameConfig,
) -> GameState {
    let mut setups = vec![PlayerSetup {
        name: "P0".into(),
        kind: PlayerKind::Active,
        commanders: commanders.iter().map(|c| defs.idx(c)).collect(),
        library,
    }];
    for i in 0..dummies {
        setups.push(PlayerSetup {
            name: format!("Dummy{}", i + 1),
            kind: PlayerKind::Dummy,
            commanders: vec![],
            library: vec![],
        });
    }
    GameState::new(config, defs.defs.clone(), setups)
}

/// Stack the library so that `top` cards come first (in order). Use after construction only in tests:
/// it re-creates the hand from the new top 7 when called before keeping.
pub fn set_library_top(st: &mut GameState, p: PlayerId, top: &[DefIdx]) {
    // Return hand to library, then order library: requested cards first.
    for c in st.zones.hand[p as usize].clone() {
        st.move_to(c, Zone::Library(p), true);
    }
    let lib = st.zones.library[p as usize].clone();
    let mut ordered = vec![];
    let mut rest = lib.clone();
    for &d in top {
        if let Some(i) = rest.iter().position(|&id| st.obj(id).def == d) {
            ordered.push(rest.remove(i));
        } else {
            panic!("card def {d} not in library");
        }
    }
    ordered.extend(rest);
    st.zones.library[p as usize] = ordered;
    st.draw(p, 7);
}

/// Pass priority until the given step of the given player's turn number (that player's count).
pub fn pass_until(st: &mut GameState, step: Step, player_turn: u32) {
    for _ in 0..10_000 {
        if st.is_over() {
            return;
        }
        if st.turn.step == step
            && st.player(st.turn.active).turns_taken == player_turn
            && matches!(st.pending, Pending::Priority { .. })
        {
            return;
        }
        let a = default_action(st);
        st.apply(a).unwrap();
    }
    panic!("pass_until did not reach {step:?}");
}

/// The "do nothing" action for the pending decision.
pub fn default_action(st: &GameState) -> Action {
    let acts = st.legal_actions();
    for pref in [
        Action::Keep,
        Action::PassPriority,
        Action::FinishDeclaration,
    ] {
        if acts.contains(&pref) {
            return pref;
        }
    }
    acts[0].clone()
}

pub fn find<'a>(acts: &'a [Action], pred: impl Fn(&Action) -> bool) -> Option<&'a Action> {
    acts.iter().find(|a| pred(a))
}

pub fn on_battlefield(st: &GameState, name: &str) -> Vec<ObjectId> {
    st.zones
        .battlefield
        .iter()
        .copied()
        .filter(|&id| st.name(id) == name)
        .collect()
}

pub fn in_hand(st: &GameState, p: PlayerId, name: &str) -> Option<ObjectId> {
    st.hand(p).iter().copied().find(|&id| st.name(id) == name)
}
