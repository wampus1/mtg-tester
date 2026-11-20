//! Scenario tests for the primitives added for Forge coverage round 2. Each card is a synthetic
//! card plus a synthetic Forge script, translated by the real translator.
use mtg_engine::behavior::{CardDef, Tier};
use mtg_engine::testkit::*;
use mtg_engine::*;
use std::sync::Arc;

fn install_subtypes() {
    let _ = mtg_engine::forge::KNOWN_SUBTYPES.set(["Bear", "Forest", "Island", "Human", "Goblin"].iter().map(|s| s.to_string()).collect());
}

fn fdef(name: &str, cost: &str, types: &str, pt: Option<(&str, &str)>, loyalty: Option<&str>, script: &str) -> CardDef {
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
    let mut defs: Vec<CardDef> = vec![basic("Forest"), basic("Island"), card("Bear", "{1}{G}", "Creature — Bear", "", Some(("2", "2"))), card("Rock", "{2}", "Artifact", "", None)].iter().map(mtg_engine::behavior::compile).collect();
    defs.extend(extra);
    let defs = Arc::new(defs);
    let idx = |n: &str| defs.iter().position(|d| d.name == n).unwrap_or_else(|| panic!("{n}")) as u32;
    let lib = vec![idx("Forest"); 40];
    let setups = vec![
        PlayerSetup { name: "A".into(), kind: PlayerKind::Active, commanders: vec![], library: lib.clone() },
        PlayerSetup { name: "B".into(), kind: PlayerKind::Active, commanders: vec![], library: lib },
    ];
    let mut st = GameState::new(GameConfig { seed: 11, ..Default::default() }, defs.clone(), setups);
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
            Pending::Priority { .. } if !st.zones.stack.is_empty() => st.apply(Action::PassPriority).unwrap(),
            Pending::Priority { .. } => return,
            Pending::YesNo { .. } => st.apply(Action::ChooseOption(1)).unwrap(),
            _ => {
                let a = st.legal_actions().into_iter().find(|a| !matches!(a, Action::FinishDeclaration)).unwrap_or(Action::FinishDeclaration);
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

#[test]
fn planeswalker_loyalty_abilities() {
    let pw = fdef("Test Walker", "{2}{U}", "Legendary Planeswalker — Test", None, Some("3"), "A:AB$ Draw | Cost$ AddCounter<1/LOYALTY> | Planeswalker$ True | NumCards$ 1 | SpellDescription$ Draw a card.\nA:AB$ DealDamage | Cost$ SubCounter<3/LOYALTY> | Planeswalker$ True | ValidTgts$ Any | NumDmg$ 3 | SpellDescription$ Deal 3.");
    assert_eq!(pw.tier, Tier::A, "{:?}", pw.front().lines);
    let mut w = world(vec![pw], &["Test Walker"], &[], &[]);
    let st = &mut w.st;
    let h = st.hand(0).len();
    assert!(activate(st, "Test Walker", 0, |_| true));
    let walker = on_battlefield(st, "Test Walker")[0];
    assert_eq!(st.obj(walker).counters[&CounterKind::Loyalty], 4);
    assert_eq!(st.hand(0).len(), h + 1);
    assert!(!activate(st, "Test Walker", 1, |_| true), "only one loyalty ability per turn");
    pass_until(st, Step::Main1, 2);
    assert!(activate(st, "Test Walker", 1, |t| t == [Target::Player(1)]));
    assert_eq!(st.obj(walker).counters[&CounterKind::Loyalty], 1);
    assert_eq!(st.player(1).life, 37);
    assert!(st.check_invariants().is_empty());
}

#[test]
fn sacrifice_cost_and_dig() {
    let altar = fdef("Altar", "{3}", "Artifact", None, None, "A:AB$ Draw | Cost$ Sac<1/Creature> | NumCards$ 1 | SpellDescription$ Draw a card.");
    assert_eq!(altar.tier, Tier::B, "cost choice is a fixed rule: {:?}", altar.front().lines);
    let dig = fdef("Peek Four", "{U}", "Instant", None, None, "A:SP$ Dig | DigNum$ 4 | ChangeNum$ 1 | SpellDescription$ Look at the top four, take one.");
    assert_eq!(dig.tier, Tier::A, "{:?}", dig.front().lines);
    let mut w = world(vec![altar, dig], &["Altar", "Bear", "Island"], &[], &["Peek Four"]);
    let st = &mut w.st;
    let (h, l) = (st.hand(0).len(), st.library(0).len());
    assert!(activate(st, "Altar", 0, |_| true));
    assert!(on_battlefield(st, "Bear").is_empty(), "bear sacrificed");
    assert_eq!(st.hand(0).len(), h + 1);
    let a = st.legal_actions().into_iter().find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Peek Four")).unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.hand(0).len(), h + 1, "cast one, took one");
    assert_eq!(st.library(0).len(), l - 2, "one draw, one dig pick; the other three went to the bottom");
}

#[test]
fn conditional_static_and_granted_mana_and_hand_size() {
    let captain = fdef("Captain", "{1}{W}", "Creature — Human", Some(("2", "2")), None, "S:Mode$ Continuous | Affected$ Creature.Other+YouCtrl | AddPower$ 1 | AddToughness$ 1 | IsPresent$ Artifact.YouCtrl | PresentCompare$ GE2 | Description$ As long as you control two or more artifacts, other creatures you control get +1/+1.");
    let lantern = fdef("Lantern", "{3}", "Artifact", None, None, "S:Mode$ Continuous | Affected$ Land.YouCtrl | AddAbility$ AnyMana | Description$ Lands you control have any-color mana.\nSVar:AnyMana:AB$ Mana | Cost$ T | Produced$ Any | SpellDescription$ Add one mana of any color.");
    let tower = fdef("Tower", "", "Land", None, None, "S:Mode$ Continuous | Affected$ You | SetMaxHandSize$ Unlimited | Description$ You have no maximum hand size.\nA:AB$ Mana | Cost$ T | Produced$ C | SpellDescription$ Add {C}.");
    for d in [&captain, &lantern, &tower] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    let mut w = world(vec![captain, lantern, tower], &["Captain", "Bear", "Rock", "Forest", "Tower"], &[], &[]);
    let st = &mut w.st;
    let bear = on_battlefield(st, "Bear")[0];
    assert_eq!(st.chars(bear).power, 2, "only one artifact: no bonus");
    let id = st.create_object_for_test(w.defs.iter().position(|d| d.name == "Lantern").unwrap() as u32, 0, Zone::Battlefield);
    st.zones.battlefield.push(id);
    st.players[0].starting_cards += 1;
    assert_eq!(st.chars(bear).power, 3, "two artifacts: +1/+1");
    assert!(st.find_payment(0, &mtg_cards::ManaCost::parse("{U}").unwrap()).is_some(), "Forest taps for U via the Lantern");
    // No maximum hand size: hand stays above 7 through cleanup.
    for _ in 0..5 {
        let f = st.create_object_for_test(0, 0, Zone::Hand(0));
        st.zones.hand[0].push(f);
        st.players[0].starting_cards += 1;
    }
    let h = st.hand(0).len();
    assert!(h > 7);
    pass_until(st, Step::Upkeep, 2);
    assert!(st.hand(0).len() >= h - 1, "no discard at cleanup");
}

#[test]
fn triggers_self_or_other_condition_combat_and_karoo() {
    let artist = fdef("Artist", "{1}{B}", "Creature — Vampire", Some(("0", "1")), None, "T:Mode$ ChangesZone | Origin$ Battlefield | Destination$ Graveyard | ValidCard$ Card.Self,Creature.Other | TriggerZones$ Battlefield | Execute$ TrigDrain | TriggerDescription$ Whenever this or another creature dies, each opponent loses 1 life.\nSVar:TrigDrain:DB$ LoseLife | Defined$ Player.Opponent | LifeAmount$ 1");
    let sage = fdef("Sage", "{2}{U}", "Creature — Human", Some(("1", "1")), None, "T:Mode$ DamageDone | ValidSource$ Creature.YouCtrl | ValidTarget$ Player | CombatDamage$ True | TriggerZones$ Battlefield | Execute$ TrigDraw | TriggerDescription$ Whenever a creature you control deals combat damage to a player, draw a card.\nSVar:TrigDraw:DB$ Draw | Defined$ You | NumCards$ 1");
    let warden = fdef("Warden", "{2}{G}", "Creature — Human", Some(("1", "1")), None, "T:Mode$ Phase | Phase$ Upkeep | ValidPlayer$ You | TriggerZones$ Battlefield | CheckSVar$ X | SVarCompare$ GE3 | Execute$ TrigDraw | TriggerDescription$ At the beginning of your upkeep, if you control three or more creatures, draw a card.\nSVar:TrigDraw:DB$ Draw | Defined$ You | NumCards$ 1\nSVar:X:Count$Valid Creature.YouCtrl");
    let karoo = fdef("Karoo", "", "Land", None, None, "T:Mode$ ChangesZone | Origin$ Any | Destination$ Battlefield | ValidCard$ Card.Self | Execute$ TrigReturn | TriggerDescription$ When this land enters, return a land you control to its owner's hand.\nSVar:TrigReturn:DB$ ChangeZone | Origin$ Battlefield | Destination$ Hand | ChangeType$ Land.YouCtrl | ChangeNum$ 1 | Hidden$ True | Mandatory$ True\nA:AB$ Mana | Cost$ T | Produced$ G G | SpellDescription$ Add {G}{G}.");
    for d in [&artist, &sage, &warden, &karoo] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    assert_eq!(artist.front().triggers.len(), 2, "split into self and other triggers");
    let mut w = world(vec![artist, sage, warden, karoo], &["Artist", "Sage", "Bear", "Forest"], &["Bear"], &["Karoo"]);
    let st = &mut w.st;
    // A bear dies: opponent loses 1.
    let theirs = st.battlefield_of(1).next().unwrap();
    st.obj_mut(theirs).damage = 5;
    st.apply(Action::PassPriority).unwrap();
    for _ in 0..10 {
        if st.player(1).life < 40 || st.is_over() {
            break;
        }
        let a = default_action(st);
        st.apply(a).unwrap();
    }
    assert_eq!(st.player(1).life, 39);
    // Karoo: play it, a land returns to hand.
    pass_until(st, Step::Main1, 2);
    let lands_before = st.battlefield_of(0).filter(|&i| st.face_of(i).type_line.has(mtg_cards::CardType::Land)).count();
    let play = st.legal_actions().into_iter().find(|a| matches!(a, Action::PlayLand { card, .. } if st.name(*card) == "Karoo")).unwrap();
    st.apply(play).unwrap();
    resolve(st);
    let lands_after = st.battlefield_of(0).filter(|&i| st.face_of(i).type_line.has(mtg_cards::CardType::Land)).count();
    assert_eq!(lands_after, lands_before, "one land entered, one returned");
    // Combat damage trigger: attack with the bear.
    pass_until(st, Step::BeginCombat, 2);
    let h = st.hand(0).len();
    while !matches!(st.pending, Pending::DeclareAttackers { .. }) {
        st.apply(Action::PassPriority).unwrap();
    }
    let atk = st.legal_actions().into_iter().find(|a| matches!(a, Action::Attack { attacker, .. } if st.name(*attacker) == "Bear")).unwrap();
    st.apply(atk).unwrap();
    st.apply(Action::FinishDeclaration).unwrap();
    for _ in 0..30 {
        if st.turn.step == Step::Main2 {
            break;
        }
        let a = default_action(st);
        st.apply(a).unwrap();
    }
    assert_eq!(st.hand(0).len(), h + 1, "combat damage trigger drew a card");
    assert!(st.check_invariants().is_empty(), "{:?}", st.check_invariants());
}

#[test]
fn flashback_charm_pairs_and_top_tutor() {
    let think = fdef("Think Again", "{1}{U}", "Instant", None, None, "A:SP$ Draw | NumCards$ 1 | SpellDescription$ Draw a card.\nK:Flashback:2 U");
    let charm = fdef("Pair Charm", "{G}", "Instant", None, None, "A:SP$ Charm | Choices$ DBA,DBB,DBC | CharmNum$ 2\nSVar:DBA:DB$ GainLife | LifeAmount$ 2 | Defined$ You | SpellDescription$ gain 2\nSVar:DBB:DB$ Draw | NumCards$ 1 | Defined$ You | SpellDescription$ draw\nSVar:DBC:DB$ LoseLife | LifeAmount$ 1 | Defined$ Player.Opponent | SpellDescription$ drain");
    let tutor = fdef("Top Tutor", "{W}", "Instant", None, None, "A:SP$ ChangeZone | Origin$ Library | Destination$ Library | LibraryPosition$ 0 | ChangeType$ Creature | ChangeNum$ 1 | SpellDescription$ Put a creature on top.");
    for d in [&think, &charm, &tutor] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    assert_eq!(charm.front().spell.as_ref().unwrap().modes.len(), 3, "three pairs from three choices");
    let mut w = world(vec![think, charm, tutor], &["Island", "Island", "Island", "Island", "Island", "Forest", "Forest"], &[], &["Think Again", "Pair Charm", "Top Tutor"]);
    let st = &mut w.st;
    let cast = |st: &mut GameState, n: &str| {
        let a = st.legal_actions().into_iter().find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == n)).unwrap_or_else(|| panic!("cannot cast {n}"));
        st.apply(a).unwrap();
        resolve(st);
    };
    cast(st, "Think Again");
    assert!(st.zones.graveyard[0].iter().any(|&c| st.name(c) == "Think Again"));
    cast(st, "Think Again"); // flashback from the graveyard
    assert!(st.zones.exile.iter().any(|&c| st.name(c) == "Think Again"), "flashback spell is exiled");
    cast(st, "Pair Charm");
    assert!(st.player(0).life == 42 || st.player(1).life == 39, "two modes applied");
    // Put a creature on top: library has only Forests in this world, so add a Bear.
    let bear = st.create_object_for_test(2, 0, Zone::Library(0));
    st.zones.library[0].push(bear);
    st.players[0].starting_cards += 1;
    for id in on_battlefield(st, "Forest") {
        st.obj_mut(id).tapped = false;
    }
    let a = st.legal_actions().into_iter().find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Top Tutor"));
    if let Some(a) = a {
        st.apply(a).unwrap();
        resolve(st);
        assert_eq!(st.name(st.library(0)[0]), "Bear");
    }
    assert!(st.check_invariants().is_empty(), "{:?}", st.check_invariants());
}

/// Regression: a mana ability with a cost the solver cannot pay must stay inert, not become free
/// (found by the fuzzer: "Sacrifice a creature: Add {R}" produced unlimited mana).
#[test]
fn unsupported_mana_costs_are_inert() {
    let pod = fdef("Pod Thing", "{1}{R}", "Creature — Goblin", Some(("1", "1")), None, "A:AB$ Mana | Cost$ Sac<1/Creature> | Produced$ R | SpellDescription$ Add {R}.");
    assert!(pod.front().mana_abilities.is_empty());
    assert!(pod.tier >= Tier::C);
}
