//! Scenario tests for Forge conditions, amounts, costs and selector properties. Each card is
//! a synthetic card plus a synthetic Forge script, translated by the real translator.
#![allow(dead_code)]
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

fn fdef(
    name: &str,
    cost: &str,
    types: &str,
    pt: Option<(&str, &str)>,
    loyalty: Option<&str>,
    script: &str,
) -> CardDef {
    install_subtypes();
    let mut c = card(name, cost, types, "(see script)", pt);
    if let Some(l) = loyalty {
        c.faces[0].loyalty = Some(l.to_string());
    }
    let text = format!("Name:{name}\n{script}");
    mtg_engine::forge::translate(&c, &text).unwrap_or_else(|| panic!("no translation for {name}"))
}

struct World {
    st: GameState,
    defs: Arc<Vec<CardDef>>,
}

fn world(extra: Vec<CardDef>, mine: &[&str], theirs: &[&str], hand: &[&str]) -> World {
    let mut defs: Vec<CardDef> = vec![
        basic("Forest"),
        basic("Island"),
        card("Bear", "{1}{G}", "Creature — Bear", "", Some(("2", "2"))),
        card("Rock", "{2}", "Artifact", "", None),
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
            let f = st.face_of(id).clone();
            if let Some(l) = f.loyalty {
                st.obj_mut(id).counters.insert(CounterKind::Loyalty, l);
            }
            st.players[p as usize].starting_cards += 1;
        }
    }
    for n in hand {
        let id = st.create_object_for_test(idx(n), 0, Zone::Hand(0));
        st.zones.hand[0].push(id);
        st.players[0].starting_cards += 1;
    }
    pass_until(&mut st, Step::Main1, 1);
    World { st, defs }
}

fn resolve(st: &mut GameState) {
    for _ in 0..60 {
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

fn activate(st: &mut GameState, name: &str, nth: u8, pick: impl Fn(&[Target]) -> bool) -> bool {
    let a = st.legal_actions().into_iter().find(|a| matches!(a, Action::Activate { source, ability, targets } if st.name(*source) == name && *ability == nth && pick(targets)));
    match a {
        Some(a) => {
            st.apply(a).unwrap();
            resolve(st);
            true
        }
        None => false,
    }
}

fn cast(st: &mut GameState, name: &str) -> bool {
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == name));
    match a {
        Some(a) => {
            st.apply(a).unwrap();
            resolve(st);
            true
        }
        None => false,
    }
}

fn add_to_hand(st: &mut GameState, def: u32, p: u8) {
    let f = st.create_object_for_test(def, p, Zone::Hand(p));
    st.zones.hand[p as usize].push(f);
    st.players[p as usize].starting_cards += 1;
}

#[test]
fn destroyed_this_way_counts_and_math() {
    let fum = fdef("Fumi", "{G}", "Sorcery", None, None, "A:SP$ DestroyAll | ValidCards$ Creature | RememberDestroyed$ True | SubAbility$ DBGainLife | SpellDescription$ Destroy all creatures. You gain 2 life plus 1 for each creature destroyed this way.\nSVar:DBGainLife:DB$ GainLife | LifeAmount$ X\nSVar:X:Remembered$Amount/Plus.2");
    assert_eq!(fum.tier, Tier::A, "{:?}", fum.front().lines);
    let mut w = world(vec![fum], &["Forest", "Bear", "Bear"], &["Bear"], &["Fumi"]);
    let st = &mut w.st;
    let life = st.player(0).life;
    assert!(cast(st, "Fumi"));
    assert!(on_battlefield(st, "Bear").is_empty());
    assert_eq!(st.player(0).life, life + 5, "three destroyed, plus two");
    assert!(st.check_invariants().is_empty());
}

#[test]
fn each_player_discards_counts_all_players() {
    let sy = fdef("Syph", "{G}", "Sorcery", None, None, "A:SP$ Discard | Defined$ Player | NumCards$ 1 | Mode$ TgtChoose | RememberDiscarded$ True | SubAbility$ DBDraw | SpellDescription$ Each player discards a card. You draw a card for each card discarded this way.\nSVar:DBDraw:DB$ Draw | NumCards$ X\nSVar:X:Remembered$Amount");
    assert_eq!(sy.tier, Tier::A, "{:?}", sy.front().lines);
    let mut w = world(vec![sy], &["Forest"], &[], &["Syph", "Bear"]);
    let st = &mut w.st;
    add_to_hand(st, 0, 1);
    let (h0, h1) = (st.hand(0).len(), st.hand(1).len());
    assert!(cast(st, "Syph"));
    assert_eq!(st.hand(1).len(), h1 - 1);
    assert_eq!(
        st.hand(0).len(),
        h0 - 1 - 1 + 2,
        "cast, discarded one, drew two"
    );
}

#[test]
fn if_you_cant_sacrifice_persists_remembered() {
    let rust = fdef("Rusty", "{4}", "Artifact Creature — Bear", Some(("4", "4")), None, "T:Mode$ Phase | Phase$ Upkeep | ValidPlayer$ You | TriggerZones$ Battlefield | Execute$ TrigSac | TriggerDescription$ At the beginning of your upkeep, sacrifice an artifact other than CARDNAME. If you can't, tap CARDNAME and you lose 4 life.\nSVar:TrigSac:DB$ Sacrifice | Defined$ You | SacValid$ Artifact.Other | SubAbility$ DBTap | RememberSacrificed$ True\nSVar:DBTap:DB$ Tap | Defined$ Self | ConditionCheckSVar$ X | ConditionSVarCompare$ LT1 | SubAbility$ DBLoseLife\nSVar:DBLoseLife:DB$ LoseLife | Defined$ You | LifeAmount$ 4 | ConditionCheckSVar$ X | ConditionSVarCompare$ LT1 | SubAbility$ DBCleanup\nSVar:DBCleanup:DB$ Cleanup | ClearRemembered$ True\nSVar:X:Remembered$Amount");
    assert_eq!(rust.tier, Tier::A, "{:?}", rust.front().lines);
    let mut w = world(vec![rust], &["Rusty", "Rock"], &[], &[]);
    let st = &mut w.st;
    let life = st.player(0).life;
    pass_until(st, Step::Draw, 2);
    assert!(on_battlefield(st, "Rock").is_empty(), "rock sacrificed");
    assert_eq!(st.player(0).life, life, "sacrificed: no life loss");
    pass_until(st, Step::Draw, 3);
    assert_eq!(st.player(0).life, life - 4, "nothing to sacrifice: lose 4");
    let r = on_battlefield(st, "Rusty")[0];
    assert!(st.obj(r).tapped);
}

#[test]
fn selector_state_properties() {
    let purge = fdef("Purge", "{G}", "Sorcery", None, None, "A:SP$ DestroyAll | ValidCards$ Creature.nonHuman+cmcLEX | SpellDescription$ Destroy each non-Human creature with mana value X or less, where X is the number of lands you control.\nSVar:X:Count$Valid Land.YouCtrl");
    let count = fdef("Count", "{G}", "Instant", None, None, "A:SP$ GainLife | LifeAmount$ X | SpellDescription$ Gain 1 life for each creature with counters.\nSVar:X:Count$Valid Creature.HasCounters");
    assert_eq!(purge.tier, Tier::A, "{:?}", purge.front().lines);
    assert_eq!(count.tier, Tier::A, "{:?}", count.front().lines);
    let guy = mtg_engine::behavior::compile(&card(
        "Guy",
        "{W}",
        "Creature — Human",
        "",
        Some(("1", "1")),
    ));
    let big = mtg_engine::behavior::compile(&card(
        "Big",
        "{3}{G}",
        "Creature — Bear",
        "",
        Some(("4", "4")),
    ));
    let mut w = world(
        vec![purge, count, guy, big],
        &["Forest", "Forest", "Bear", "Bear", "Guy", "Big"],
        &[],
        &["Count", "Purge"],
    );
    let st = &mut w.st;
    let bear = on_battlefield(st, "Bear")[0];
    st.obj_mut(bear).counters.insert(CounterKind::PlusOne, 1);
    let life = st.player(0).life;
    assert!(cast(st, "Count"));
    assert_eq!(st.player(0).life, life + 1, "one creature has counters");
    pass_until(st, Step::Main1, 2);
    assert!(cast(st, "Purge"));
    assert!(on_battlefield(st, "Bear").is_empty(), "bears destroyed");
    assert_eq!(on_battlefield(st, "Guy").len(), 1, "Human spared");
    assert_eq!(on_battlefield(st, "Big").len(), 1, "mana value 4 > 2 lands");
}

#[test]
fn conditional_combat_restriction_and_combined_conditions() {
    let coward = fdef("Coward", "{1}{G}", "Creature — Bear", Some(("3", "3")), None, "S:Mode$ CantAttack,CantBlock | ValidCard$ Card.Self | IsPresent$ Creature.YouCtrl | PresentCompare$ LE2 | Description$ CARDNAME can't attack or block unless you control three or more creatures.");
    let both = fdef("Both", "{1}{G}", "Creature — Bear", Some(("1", "1")), None, "S:Mode$ Continuous | Affected$ Card.Self | AddPower$ 2 | IsPresent$ Forest.YouCtrl | CheckSVar$ X | SVarCompare$ GE2 | Description$ As long as you control a Forest and two or more creatures, CARDNAME gets +2/+0.\nSVar:X:Count$Valid Creature.YouCtrl");
    assert_eq!(coward.tier, Tier::A, "{:?}", coward.front().lines);
    assert_eq!(both.tier, Tier::A, "{:?}", both.front().lines);
    let mut w = world(vec![coward, both], &["Coward", "Both"], &[], &[]);
    let st = &mut w.st;
    let c = on_battlefield(st, "Coward")[0];
    let b = on_battlefield(st, "Both")[0];
    assert_eq!(st.restricted(c), (true, true), "two creatures");
    assert_eq!(st.chars(b).power, 1, "no Forest: both conditions needed");
    for name in ["Bear", "Forest"] {
        let idx = w.defs.iter().position(|d| d.name == name).unwrap() as u32;
        let id = st.create_object_for_test(idx, 0, Zone::Battlefield);
        st.zones.battlefield.push(id);
        st.players[0].starting_cards += 1;
    }
    st.bf_version += 1;
    assert_eq!(st.restricted(c), (false, false), "three creatures");
    assert_eq!(st.chars(b).power, 3);
}

#[test]
fn turn_history_and_player_amounts() {
    let morbid = fdef("Morb", "{G}", "Instant", None, None, "A:SP$ GainLife | LifeAmount$ X | SpellDescription$ Gain 1 life, or 3 if a creature died this turn.\nSVar:X:Count$Morbid.3.1");
    let dom = fdef("Dom", "{G}", "Instant", None, None, "A:SP$ Draw | NumCards$ X | SpellDescription$ Draw a card for each basic land type among lands you control plus cards you drew this turn.\nSVar:X:Count$Domain/Plus.Y\nSVar:Y:Count$YouDrewThisTurn");
    let storm = fdef("Storm", "{G}", "Instant", None, None, "A:SP$ LoseLife | Defined$ Player.Opponent | LifeAmount$ X | SpellDescription$ Each opponent loses life equal to the number of spells you cast this turn.\nSVar:X:Count$ThisTurnCast_Card.YouCtrl");
    for d in [&morbid, &dom, &storm] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    let mut w = world(
        vec![morbid, dom, storm],
        &["Forest", "Island", "Forest", "Forest", "Forest", "Bear"],
        &[],
        &["Morb", "Dom", "Storm"],
    );
    let st = &mut w.st;
    let life = st.player(0).life;
    assert!(cast(st, "Morb"));
    assert_eq!(st.player(0).life, life + 1, "nothing died");
    let bear = on_battlefield(st, "Bear")[0];
    st.move_to(bear, Zone::Graveyard(0), false);
    let morb2 = st.zones.graveyard[0]
        .iter()
        .copied()
        .find(|&c| st.name(c) == "Morb")
        .unwrap();
    // Return the spell to hand to cast it again after the death.
    let id = st.move_to(morb2, Zone::Hand(0), false);
    let _ = id;
    assert!(cast(st, "Morb"));
    assert_eq!(st.player(0).life, life + 4, "a creature died this turn");
    let drawn = st.player(0).cards_drawn_this_turn as usize;
    let h = st.hand(0).len();
    assert!(cast(st, "Dom"));
    assert_eq!(
        st.hand(0).len(),
        h - 1 + 2 + drawn,
        "Forest and Island, plus draws"
    );
    let opp = st.player(1).life;
    assert!(cast(st, "Storm"));
    assert_eq!(st.player(1).life, opp - 4, "four spells cast this turn");
}
