//! Scenario tests for Forge zone-change and casting effects (Dig, ChangeZone, ChangeZoneAll,
//! Play, Clone). Each card is a synthetic card plus a synthetic Forge script, translated by the
//! real translator.
use mtg_engine::behavior::{CardDef, Tier};
use mtg_engine::testkit::*;
use mtg_engine::*;
use std::sync::Arc;

fn install_subtypes() {
    let _ = mtg_engine::forge::KNOWN_SUBTYPES.set(
        ["Bear", "Forest", "Island", "Human", "Goblin"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
    );
}

fn fdef(name: &str, cost: &str, types: &str, pt: Option<(&str, &str)>, script: &str) -> CardDef {
    install_subtypes();
    let c = card(name, cost, types, "(see script)", pt);
    let text = format!("Name:{name}\n{script}");
    mtg_engine::forge::translate(&c, &text).unwrap_or_else(|| panic!("no translation for {name}"))
}

struct World {
    st: GameState,
}

fn world(extra: Vec<CardDef>, mine: &[&str], theirs: &[&str], hand: &[&str]) -> World {
    let mut defs: Vec<CardDef> = vec![
        basic("Forest"),
        basic("Island"),
        card("Bear", "{1}{G}", "Creature — Bear", "", Some(("2", "2"))),
        card("Rock", "{2}", "Artifact", "", None),
        card(
            "Bolt",
            "{R}",
            "Instant",
            "Bolt deals 3 damage to any target.",
            None,
        ),
        card("Ogre", "{4}{G}", "Creature — Bear", "", Some(("5", "5"))),
    ]
    .iter()
    .map(mtg_engine::behavior::compile)
    .collect();
    defs.extend(extra);
    let defs = Arc::new(defs);
    let idx = |n: &str| {
        defs.iter()
            .position(|d| d.name == n)
            .unwrap_or_else(|| panic!("{n}")) as u32
    };
    let lib = vec![idx("Forest"); 40];
    let setups = vec![
        PlayerSetup {
            name: "A".into(),
            kind: PlayerKind::Active,
            commanders: vec![],
            library: lib.clone(),
        },
        PlayerSetup {
            name: "B".into(),
            kind: PlayerKind::Active,
            commanders: vec![],
            library: lib,
        },
    ];
    let mut st = GameState::new(
        GameConfig {
            seed: 11,
            ..Default::default()
        },
        defs.clone(),
        setups,
    );
    st.apply(Action::Keep).unwrap();
    st.apply(Action::Keep).unwrap();
    for (p, names) in [(0u8, mine), (1u8, theirs)] {
        for n in names.iter() {
            let id = st.create_object_for_test(idx(n), p, Zone::Battlefield);
            st.zones.battlefield.push(id);
            st.players[p as usize].starting_cards += 1;
        }
    }
    for n in hand {
        let id = st.create_object_for_test(idx(n), 0, Zone::Hand(0));
        st.zones.hand[0].push(id);
        st.players[0].starting_cards += 1;
    }
    pass_until(&mut st, Step::Main1, 1);
    World { st }
}

fn def_idx(st: &GameState, n: &str) -> u32 {
    st.defs
        .iter()
        .position(|d| d.name == n)
        .unwrap_or_else(|| panic!("{n}")) as u32
}

/// Put a new card on top of a player's library.
fn lib_top(st: &mut GameState, p: u8, n: &str) -> ObjectId {
    let id = st.create_object_for_test(def_idx(st, n), p, Zone::Library(p));
    st.zones.library[p as usize].insert(0, id);
    st.players[p as usize].starting_cards += 1;
    id
}

/// Put a new card into a zone (graveyard, hand or exile) for a player.
fn add_card(st: &mut GameState, p: u8, n: &str, z: Zone) -> ObjectId {
    let id = st.create_object_for_test(def_idx(st, n), p, z);
    match z {
        Zone::Graveyard(q) => st.zones.graveyard[q as usize].push(id),
        Zone::Hand(q) => st.zones.hand[q as usize].push(id),
        Zone::Exile => st.zones.exile.push(id),
        Zone::Battlefield => st.zones.battlefield.push(id),
        _ => panic!("zone"),
    }
    st.players[p as usize].starting_cards += 1;
    id
}

fn resolve(st: &mut GameState) {
    for _ in 0..80 {
        match &st.pending {
            Pending::Priority { .. } if !st.zones.stack.is_empty() => {
                st.apply(Action::PassPriority).unwrap()
            }
            Pending::Priority { .. } => return,
            Pending::YesNo { .. } => st.apply(Action::ChooseOption(1)).unwrap(),
            _ => {
                let a = st
                    .legal_actions()
                    .into_iter()
                    .find(|a| !matches!(a, Action::FinishDeclaration))
                    .unwrap_or(Action::FinishDeclaration);
                st.apply(a).unwrap();
            }
        }
    }
}

fn cast(st: &mut GameState, n: &str) {
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == n))
        .unwrap_or_else(|| panic!("cannot cast {n}"));
    st.apply(a).unwrap();
    resolve(st);
}

fn ok(st: &GameState) {
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

fn names(st: &GameState, ids: &[ObjectId]) -> Vec<String> {
    ids.iter().map(|&c| st.name(c)).collect()
}

#[test]
fn dig_variable_number_to_top_rest_bottom() {
    // Thassa's Oracle-like: look at the top X (creatures you control), put up to one on top,
    // the rest on the bottom in a random order.
    let d = fdef("Oracle Peek", "{U}", "Sorcery", None, "A:SP$ Dig | DigNum$ X | ChangeNum$ 1 | DestinationZone$ Library | LibraryPosition$ 0 | RestRandomOrder$ True | Optional$ True | ChangeValid$ Creature | SpellDescription$ Peek.\nSVar:X:Count$Valid Creature.YouCtrl");
    assert_eq!(d.tier, Tier::A, "{:?}", d.front().lines);
    let mut w = world(
        vec![d],
        &["Island", "Bear", "Bear", "Bear"],
        &[],
        &["Oracle Peek"],
    );
    let st = &mut w.st;
    lib_top(st, 0, "Bear");
    lib_top(st, 0, "Forest");
    lib_top(st, 0, "Forest");
    let l = st.library(0).len();
    cast(st, "Oracle Peek");
    assert_eq!(st.library(0).len(), l);
    assert_eq!(st.name(st.library(0)[0]), "Bear", "the bear is put on top");
    let bottom = names(st, &st.library(0)[l - 2..]);
    assert_eq!(bottom, vec!["Forest", "Forest"]);
    ok(st);
}

#[test]
fn dig_opponents_library_to_exile_and_rest_to_graveyard() {
    let mill = fdef("Void Peek", "{G}", "Sorcery", None, "A:SP$ Dig | Defined$ Player.Opponent | DigNum$ 3 | ChangeNum$ All | DestinationZone$ Exile | SpellDescription$ Each opponent exiles the top three.");
    assert_eq!(mill.tier, Tier::A, "{:?}", mill.front().lines);
    let pick = fdef("Grave Pick", "{G}", "Sorcery", None, "A:SP$ Dig | DigNum$ 4 | ChangeNum$ Any | ChangeValid$ Land | DestinationZone$ Hand | DestinationZone2$ Graveyard | SpellDescription$ Look at four; take any number of lands, the rest into the graveyard.");
    assert_eq!(pick.tier, Tier::A, "{:?}", pick.front().lines);
    let mut w = world(
        vec![mill, pick],
        &["Forest", "Forest"],
        &[],
        &["Void Peek", "Grave Pick"],
    );
    let st = &mut w.st;
    let l1 = st.library(1).len();
    cast(st, "Void Peek");
    assert_eq!(st.library(1).len(), l1 - 3);
    assert_eq!(st.zones.exile.len(), 3);
    lib_top(st, 0, "Bear");
    lib_top(st, 0, "Rock");
    let (h, g) = (st.hand(0).len(), st.zones.graveyard[0].len());
    cast(st, "Grave Pick");
    // Two lands taken (the test resolver picks every option), Bear and Rock to the graveyard.
    assert_eq!(st.hand(0).len(), h - 1 + 2);
    let gy = names(st, &st.zones.graveyard[0]);
    assert!(gy.contains(&"Bear".to_string()) && gy.contains(&"Rock".to_string()));
    assert_eq!(st.zones.graveyard[0].len(), g + 3, "spell plus two cards");
    ok(st);
}

#[test]
fn search_variable_number_to_graveyard_and_library_positions() {
    let entomb = fdef("Grave Tutor", "{G}", "Instant", None, "A:SP$ ChangeZone | Origin$ Library | Destination$ Graveyard | ChangeType$ Creature | ChangeNum$ X | SpellDescription$ Search for up to X creatures, put them into your graveyard.\nSVar:X:Count$Valid Land.YouCtrl");
    assert_eq!(entomb.tier, Tier::A, "{:?}", entomb.front().lines);
    let tuck = fdef("Tuck", "{G}", "Instant", None, "A:SP$ ChangeZone | ValidTgts$ Creature | Origin$ Battlefield | Destination$ Library | LibraryPosition$ 2 | SpellDescription$ Put target creature third from the top.");
    assert_eq!(tuck.tier, Tier::A, "{:?}", tuck.front().lines);
    let warp = fdef("Warp", "{G}", "Instant", None, "A:SP$ ChangeZone | ValidTgts$ Permanent | Origin$ Battlefield | Destination$ Library | Shuffle$ True | SpellDescription$ Shuffle target permanent into its owner's library.");
    assert_eq!(warp.tier, Tier::A, "{:?}", warp.front().lines);
    let mut w = world(
        vec![entomb, tuck, warp],
        &["Forest", "Forest", "Forest"],
        &["Ogre", "Rock"],
        &["Grave Tutor", "Tuck", "Warp"],
    );
    let st = &mut w.st;
    for _ in 0..4 {
        lib_top(st, 0, "Bear");
    }
    cast(st, "Grave Tutor");
    let bears = st.zones.graveyard[0]
        .iter()
        .filter(|&&c| st.name(c) == "Bear")
        .count();
    assert_eq!(bears, 3, "X = three lands");
    let ogre = on_battlefield(st, "Ogre")[0];
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Tuck" && targets == &vec![Target::Object(ogre)]))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert!(on_battlefield(st, "Ogre").is_empty());
    assert_eq!(st.name(st.library(1)[2]), "Ogre", "third from the top");
    let l = st.library(1).len();
    let rock = on_battlefield(st, "Rock")[0];
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Warp" && targets == &vec![Target::Object(rock)]))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert!(on_battlefield(st, "Rock").is_empty());
    assert_eq!(
        st.library(1).len(),
        l + 1,
        "shuffled into its owner's library"
    );
    ok(st);
}

#[test]
fn search_library_and_graveyard_for_a_named_card() {
    let d = fdef("Find Ogre", "{G}", "Sorcery", None, "A:SP$ ChangeZone | Origin$ Library | OriginAlternative$ Graveyard | Destination$ Hand | ChangeType$ Card.YouOwn+namedOgre | ChangeNum$ 1 | SpellDescription$ Search your library and/or graveyard for a card named Ogre.");
    assert_eq!(d.tier, Tier::A, "{:?}", d.front().lines);
    let mut w = world(vec![d], &["Forest"], &[], &["Find Ogre"]);
    let st = &mut w.st;
    add_card(st, 0, "Bear", Zone::Graveyard(0));
    add_card(st, 0, "Ogre", Zone::Graveyard(0));
    cast(st, "Find Ogre");
    assert!(in_hand(st, 0, "Ogre").is_some(), "found in the graveyard");
    assert!(in_hand(st, 0, "Bear").is_none());
    ok(st);
}

#[test]
fn cast_exiled_cards_without_paying() {
    let d = fdef("Free Peek", "{G}", "Sorcery", None, "A:SP$ Dig | DigNum$ 2 | ChangeNum$ All | DestinationZone$ Exile | RememberChanged$ True | SubAbility$ DBPlay | SpellDescription$ Exile the top two, cast any number free.\nSVar:DBPlay:DB$ Play | Valid$ Card.IsRemembered | ValidZone$ Exile | ValidSA$ Spell | WithoutManaCost$ True | Optional$ True | Amount$ All | Controller$ You");
    assert_eq!(d.tier, Tier::A, "{:?}", d.front().lines);
    let mut w = world(vec![d], &["Forest"], &[], &["Free Peek"]);
    let st = &mut w.st;
    lib_top(st, 0, "Bolt");
    lib_top(st, 0, "Bear");
    let life = st.player(1).life;
    // Cast Free Peek, then answer the free-cast offers by targeting the opponent.
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Free Peek"))
        .unwrap();
    st.apply(a).unwrap();
    for _ in 0..40 {
        match &st.pending {
            Pending::CastFree { options, .. } => {
                let i = options
                    .iter()
                    .position(|o| o.targets.is_empty() || o.targets == vec![Target::Player(1)])
                    .unwrap();
                st.apply(Action::ChooseOption(i as u32)).unwrap();
            }
            Pending::Priority { .. } if st.zones.stack.is_empty() => break,
            Pending::Priority { .. } => st.apply(Action::PassPriority).unwrap(),
            Pending::YesNo { .. } => st.apply(Action::ChooseOption(1)).unwrap(),
            _ => {
                let a = default_action(st);
                st.apply(a).unwrap();
            }
        }
    }
    assert_eq!(on_battlefield(st, "Bear").len(), 1, "bear cast for free");
    assert_eq!(st.player(1).life, life - 3, "bolt cast for free");
    assert!(st.zones.graveyard[0].iter().any(|&c| st.name(c) == "Bolt"));
    assert_eq!(st.player(0).spells_cast_this_turn, 3);
    ok(st);
}
