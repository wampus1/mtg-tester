//! Scenario tests for the Forge choice APIs (ChooseCard, GenericChoice, ChooseSource, TwoPiles,
//! NameCard, RepeatEach, Chooser). Each card is a synthetic card plus a synthetic Forge script,
//! translated by the real translator.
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
        card(
            "Big Bear",
            "{4}{G}",
            "Creature — Bear",
            "",
            Some(("5", "5")),
        ),
        card("Rock", "{2}", "Artifact", "", None),
        card("Charm", "{1}", "Enchantment", "", None),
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

type Picker<'a> = &'a dyn Fn(&GameState, u8, &str, &[ObjectId]) -> Option<ObjectId>;

/// Resolve the stack; `pick` answers card choices (None = finish), yes/no answers are "yes".
fn resolve_with(st: &mut GameState, pick: Picker) {
    for _ in 0..80 {
        match st.pending.clone() {
            Pending::Priority { .. } if !st.zones.stack.is_empty() => {
                st.apply(Action::PassPriority).unwrap()
            }
            Pending::Priority { .. } => return,
            Pending::YesNo { .. } => st.apply(Action::ChooseOption(1)).unwrap(),
            Pending::Choose {
                player,
                purpose,
                options,
                picked,
                min,
                ..
            } => {
                let left: Vec<ObjectId> = options
                    .iter()
                    .copied()
                    .filter(|o| !picked.contains(o))
                    .collect();
                match pick(st, player, &purpose, &left) {
                    Some(o) => st.apply(Action::Pick(o)).unwrap(),
                    None if picked.len() as u32 >= min => {
                        st.apply(Action::FinishDeclaration).unwrap()
                    }
                    None => st.apply(Action::Pick(left[0])).unwrap(),
                }
            }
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

fn first(_: &GameState, _: u8, _: &str, o: &[ObjectId]) -> Option<ObjectId> {
    o.first().copied()
}

fn cast(st: &mut GameState, name: &str, pick: Picker) {
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == name))
        .unwrap_or_else(|| panic!("cannot cast {name}"));
    st.apply(a).unwrap();
    resolve_with(st, pick);
}

fn names_of(st: &GameState, p: u8) -> Vec<String> {
    let mut v: Vec<String> = st.battlefield_of(p).map(|o| st.name(o)).collect();
    v.sort();
    v
}

fn creatures(st: &GameState, p: u8) -> Vec<String> {
    names_of(st, p)
        .into_iter()
        .filter(|n| n.contains("Bear"))
        .collect()
}

#[test]
fn choose_a_creature_destroy_the_rest() {
    let sp = fdef(
        "Dune Test",
        "{G}",
        "Sorcery",
        None,
        "A:SP$ ChooseCard | Defined$ You | Amount$ 1 | Choices$ Creature | SubAbility$ DBDestroyAll | SpellDescription$ Choose up to one creature. Destroy the rest.\nSVar:DBDestroyAll:DB$ DestroyAll | ValidCards$ Creature.nonChosenCard",
    );
    assert_eq!(sp.tier, Tier::A, "{:?}", sp.front().lines);
    let mut w = world(
        vec![sp],
        &["Forest", "Bear", "Big Bear"],
        &["Bear", "Big Bear"],
        &["Dune Test"],
    );
    let st = &mut w.st;
    // The chooser is told the chosen card is spared, and keeps its own Big Bear.
    let pick = |st: &GameState, p: u8, purpose: &str, o: &[ObjectId]| {
        assert_eq!(p, 0);
        assert_eq!(purpose, "choose (helpful)");
        o.iter()
            .copied()
            .find(|&x| st.name(x) == "Big Bear" && st.obj(x).controller == 0)
    };
    cast(st, "Dune Test", &pick);
    assert_eq!(creatures(st, 0), vec!["Big Bear"]);
    assert!(creatures(st, 1).is_empty());
    assert!(st.check_invariants().is_empty());
}

#[test]
fn each_player_chooses_one_they_control() {
    let sp = fdef(
        "Reckon Test",
        "{G}",
        "Sorcery",
        None,
        "A:SP$ ChooseCard | Defined$ Player | Amount$ 1 | Choices$ Creature | ControlledByPlayer$ Chooser | Mandatory$ True | SubAbility$ DBDestroyAll | SpellDescription$ Each player chooses a creature they control. Destroy the rest.\nSVar:DBDestroyAll:DB$ DestroyAll | ValidCards$ Creature.!ChosenCard",
    );
    assert_eq!(sp.tier, Tier::A, "{:?}", sp.front().lines);
    let mut w = world(
        vec![sp],
        &["Forest", "Bear", "Big Bear"],
        &["Bear", "Big Bear"],
        &["Reckon Test"],
    );
    let st = &mut w.st;
    let pick = |st: &GameState, p: u8, _: &str, o: &[ObjectId]| {
        // Only the chooser's own creatures are offered.
        assert!(o.iter().all(|&x| st.obj(x).controller == p));
        let want = if p == 0 { "Big Bear" } else { "Bear" };
        o.iter().copied().find(|&x| st.name(x) == want)
    };
    cast(st, "Reckon Test", &pick);
    assert_eq!(creatures(st, 0), vec!["Big Bear"]);
    assert_eq!(creatures(st, 1), vec!["Bear"]);
    assert!(st.check_invariants().is_empty());
}

#[test]
fn choose_one_of_each_type_sacrifice_the_rest() {
    let sp = fdef(
        "Cata Test",
        "{G}",
        "Sorcery",
        None,
        "A:SP$ ChooseCard | Defined$ Player | Choices$ Permanent | ChooseEach$ Artifact & Creature & Land | ControlledByPlayer$ Chooser | Mandatory$ True | Reveal$ True | SubAbility$ SacAllOthers | SpellDescription$ Each player chooses an artifact, a creature and a land they control, then sacrifices the rest.\nSVar:SacAllOthers:DB$ SacrificeAll | ValidCards$ Permanent.nonChosenCard",
    );
    assert_eq!(sp.tier, Tier::A, "{:?}", sp.front().lines);
    let mut w = world(
        vec![sp],
        &[
            "Forest", "Forest", "Bear", "Big Bear", "Rock", "Rock", "Charm",
        ],
        &["Island", "Bear", "Bear"],
        &["Cata Test"],
    );
    let st = &mut w.st;
    cast(st, "Cata Test", &first);
    let mine = names_of(st, 0);
    assert_eq!(mine.len(), 3, "{mine:?}");
    assert!(mine.iter().any(|n| n == "Rock"));
    assert!(mine.iter().any(|n| n == "Forest"));
    assert!(
        !mine.iter().any(|n| n == "Charm"),
        "no enchantment was kept"
    );
    assert_eq!(names_of(st, 1), vec!["Bear", "Island"]);
    assert!(st.check_invariants().is_empty());
}

#[test]
fn chosen_at_random_and_defined_chosen_card() {
    let sp = fdef(
        "Random Test",
        "{G}",
        "Sorcery",
        None,
        "A:SP$ ChooseCard | Defined$ You | Choices$ Creature.OppCtrl | AtRandom$ True | SubAbility$ DBDamage | SpellDescription$ Choose a creature an opponent controls at random. It deals 7 damage to it.\nSVar:DBDamage:DB$ DealDamage | Defined$ ChosenCard | NumDmg$ 7",
    );
    assert_eq!(sp.tier, Tier::A, "{:?}", sp.front().lines);
    let mut w = world(
        vec![sp],
        &["Forest", "Bear"],
        &["Bear", "Big Bear", "Bear"],
        &["Random Test"],
    );
    let st = &mut w.st;
    let never = |_: &GameState, _: u8, p: &str, _: &[ObjectId]| -> Option<ObjectId> {
        panic!("a random choice asked a player: {p}")
    };
    cast(st, "Random Test", &never);
    assert_eq!(creatures(st, 1).len(), 2, "exactly one was chosen");
    assert_eq!(creatures(st, 0), vec!["Bear"]);
}

#[test]
fn opponent_chooses_and_harm_hint() {
    // "Target opponent chooses a creature they control; destroy it."
    let sp = fdef(
        "Edict Test",
        "{G}",
        "Instant",
        None,
        "A:SP$ ChooseCard | ValidTgts$ Opponent | Choices$ Creature.TargetedPlayerCtrl | Mandatory$ True | SubAbility$ DBDestroy | SpellDescription$ Target opponent chooses a creature they control. Destroy it.\nSVar:DBDestroy:DB$ Destroy | Defined$ ChosenCard",
    );
    assert_eq!(sp.tier, Tier::A, "{:?}", sp.front().lines);
    let mut w = world(
        vec![sp],
        &["Forest", "Bear"],
        &["Bear", "Big Bear"],
        &["Edict Test"],
    );
    let st = &mut w.st;
    let pick = |st: &GameState, p: u8, purpose: &str, o: &[ObjectId]| {
        assert_eq!(p, 1, "the targeted opponent chooses");
        assert_eq!(purpose, "choose (harmful)");
        assert!(o.iter().all(|&x| st.obj(x).controller == 1));
        o.iter().copied().find(|&x| st.name(x) == "Bear")
    };
    cast(st, "Edict Test", &pick);
    assert_eq!(creatures(st, 1), vec!["Big Bear"]);
    assert_eq!(creatures(st, 0), vec!["Bear"]);
}

#[test]
fn chosen_card_is_remembered_by_the_source() {
    // An activated ability chooses a creature; a later activation pumps "the chosen creature".
    let src = fdef(
        "Chooser Rock",
        "{1}",
        "Artifact",
        None,
        "A:AB$ ChooseCard | Cost$ 1 | Choices$ Creature.YouCtrl | Mandatory$ True | SpellDescription$ Choose a creature you control.\nA:AB$ Pump | Cost$ T | Defined$ ChosenCard | NumAtt$ +3 | SpellDescription$ The chosen creature gets +3/+0 until end of turn.",
    );
    assert_eq!(src.tier, Tier::A, "{:?}", src.front().lines);
    let mut w = world(
        vec![src],
        &["Forest", "Forest", "Chooser Rock", "Bear", "Big Bear"],
        &[],
        &[],
    );
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Activate { source, ability: 0, .. } if st.name(*source) == "Chooser Rock"))
        .unwrap();
    st.apply(a).unwrap();
    let pick = |st: &GameState, _: u8, _: &str, o: &[ObjectId]| {
        o.iter().copied().find(|&x| st.name(x) == "Bear")
    };
    resolve_with(st, &pick);
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Activate { source, ability: 1, .. } if st.name(*source) == "Chooser Rock"))
        .unwrap();
    st.apply(a).unwrap();
    resolve_with(st, &first);
    let bear = st
        .battlefield_of(0)
        .find(|&o| st.name(o) == "Bear")
        .unwrap();
    let big = st
        .battlefield_of(0)
        .find(|&o| st.name(o) == "Big Bear")
        .unwrap();
    assert_eq!(st.chars(bear).power, 5);
    assert_eq!(st.chars(big).power, 5);
}
