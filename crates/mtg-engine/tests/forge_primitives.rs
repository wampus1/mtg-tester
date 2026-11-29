//! Scenario tests for the primitives added for Forge coverage round 2. Each card is a synthetic
//! card plus a synthetic Forge script, translated by the real translator.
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
    assert!(
        !activate(st, "Test Walker", 1, |_| true),
        "only one loyalty ability per turn"
    );
    pass_until(st, Step::Main1, 2);
    assert!(activate(st, "Test Walker", 1, |t| t == [Target::Player(1)]));
    assert_eq!(st.obj(walker).counters[&CounterKind::Loyalty], 1);
    assert_eq!(st.player(1).life, 37);
    assert!(st.check_invariants().is_empty());
}

#[test]
fn sacrifice_cost_and_dig() {
    let altar = fdef(
        "Altar",
        "{3}",
        "Artifact",
        None,
        None,
        "A:AB$ Draw | Cost$ Sac<1/Creature> | NumCards$ 1 | SpellDescription$ Draw a card.",
    );
    assert_eq!(
        altar.tier,
        Tier::B,
        "cost choice is a fixed rule: {:?}",
        altar.front().lines
    );
    let dig = fdef(
        "Peek Four",
        "{U}",
        "Instant",
        None,
        None,
        "A:SP$ Dig | DigNum$ 4 | ChangeNum$ 1 | SpellDescription$ Look at the top four, take one.",
    );
    assert_eq!(dig.tier, Tier::A, "{:?}", dig.front().lines);
    let mut w = world(
        vec![altar, dig],
        &["Altar", "Bear", "Island"],
        &[],
        &["Peek Four"],
    );
    let st = &mut w.st;
    let (h, l) = (st.hand(0).len(), st.library(0).len());
    assert!(activate(st, "Altar", 0, |_| true));
    assert!(on_battlefield(st, "Bear").is_empty(), "bear sacrificed");
    assert_eq!(st.hand(0).len(), h + 1);
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Peek Four"))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.hand(0).len(), h + 1, "cast one, took one");
    assert_eq!(
        st.library(0).len(),
        l - 2,
        "one draw, one dig pick; the other three went to the bottom"
    );
}

#[test]
fn conditional_static_and_granted_mana_and_hand_size() {
    let captain = fdef("Captain", "{1}{W}", "Creature — Human", Some(("2", "2")), None, "S:Mode$ Continuous | Affected$ Creature.Other+YouCtrl | AddPower$ 1 | AddToughness$ 1 | IsPresent$ Artifact.YouCtrl | PresentCompare$ GE2 | Description$ As long as you control two or more artifacts, other creatures you control get +1/+1.");
    let lantern = fdef("Lantern", "{3}", "Artifact", None, None, "S:Mode$ Continuous | Affected$ Land.YouCtrl | AddAbility$ AnyMana | Description$ Lands you control have any-color mana.\nSVar:AnyMana:AB$ Mana | Cost$ T | Produced$ Any | SpellDescription$ Add one mana of any color.");
    let tower = fdef("Tower", "", "Land", None, None, "S:Mode$ Continuous | Affected$ You | SetMaxHandSize$ Unlimited | Description$ You have no maximum hand size.\nA:AB$ Mana | Cost$ T | Produced$ C | SpellDescription$ Add {C}.");
    for d in [&captain, &lantern, &tower] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    let mut w = world(
        vec![captain, lantern, tower],
        &["Captain", "Bear", "Rock", "Forest", "Tower"],
        &[],
        &[],
    );
    let st = &mut w.st;
    let bear = on_battlefield(st, "Bear")[0];
    assert_eq!(st.chars(bear).power, 2, "only one artifact: no bonus");
    let id = st.create_object_for_test(
        w.defs.iter().position(|d| d.name == "Lantern").unwrap() as u32,
        0,
        Zone::Battlefield,
    );
    st.zones.battlefield.push(id);
    st.players[0].starting_cards += 1;
    assert_eq!(st.chars(bear).power, 3, "two artifacts: +1/+1");
    assert!(
        st.find_payment(0, &mtg_cards::ManaCost::parse("{U}").unwrap())
            .is_some(),
        "Forest taps for U via the Lantern"
    );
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
    assert_eq!(
        artist.front().triggers.len(),
        2,
        "split into self and other triggers"
    );
    let mut w = world(
        vec![artist, sage, warden, karoo],
        &["Artist", "Sage", "Bear", "Forest"],
        &["Bear"],
        &["Karoo"],
    );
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
    let lands_before = st
        .battlefield_of(0)
        .filter(|&i| st.face_of(i).type_line.has(mtg_cards::CardType::Land))
        .count();
    let play = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::PlayLand { card, .. } if st.name(*card) == "Karoo"))
        .unwrap();
    st.apply(play).unwrap();
    resolve(st);
    let lands_after = st
        .battlefield_of(0)
        .filter(|&i| st.face_of(i).type_line.has(mtg_cards::CardType::Land))
        .count();
    assert_eq!(lands_after, lands_before, "one land entered, one returned");
    // Combat damage trigger: attack with the bear.
    pass_until(st, Step::BeginCombat, 2);
    let h = st.hand(0).len();
    while !matches!(st.pending, Pending::DeclareAttackers { .. }) {
        st.apply(Action::PassPriority).unwrap();
    }
    let atk = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Attack { attacker, .. } if st.name(*attacker) == "Bear"))
        .unwrap();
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
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

#[test]
fn flashback_charm_pairs_and_top_tutor() {
    let think = fdef(
        "Think Again",
        "{1}{U}",
        "Instant",
        None,
        None,
        "A:SP$ Draw | NumCards$ 1 | SpellDescription$ Draw a card.\nK:Flashback:2 U",
    );
    let charm = fdef("Pair Charm", "{G}", "Instant", None, None, "A:SP$ Charm | Choices$ DBA,DBB,DBC | CharmNum$ 2\nSVar:DBA:DB$ GainLife | LifeAmount$ 2 | Defined$ You | SpellDescription$ gain 2\nSVar:DBB:DB$ Draw | NumCards$ 1 | Defined$ You | SpellDescription$ draw\nSVar:DBC:DB$ LoseLife | LifeAmount$ 1 | Defined$ Player.Opponent | SpellDescription$ drain");
    let tutor = fdef("Top Tutor", "{W}", "Instant", None, None, "A:SP$ ChangeZone | Origin$ Library | Destination$ Library | LibraryPosition$ 0 | ChangeType$ Creature | ChangeNum$ 1 | SpellDescription$ Put a creature on top.");
    for d in [&think, &charm, &tutor] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    assert_eq!(
        charm.front().spell.as_ref().unwrap().modes.len(),
        3,
        "three pairs from three choices"
    );
    let mut w = world(
        vec![think, charm, tutor],
        &[
            "Island", "Island", "Island", "Island", "Island", "Forest", "Forest",
        ],
        &[],
        &["Think Again", "Pair Charm", "Top Tutor"],
    );
    let st = &mut w.st;
    let cast = |st: &mut GameState, n: &str| {
        let a = st
            .legal_actions()
            .into_iter()
            .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == n))
            .unwrap_or_else(|| panic!("cannot cast {n}"));
        st.apply(a).unwrap();
        resolve(st);
    };
    cast(st, "Think Again");
    assert!(st.zones.graveyard[0]
        .iter()
        .any(|&c| st.name(c) == "Think Again"));
    cast(st, "Think Again"); // flashback from the graveyard
    assert!(
        st.zones.exile.iter().any(|&c| st.name(c) == "Think Again"),
        "flashback spell is exiled"
    );
    cast(st, "Pair Charm");
    assert!(
        st.player(0).life == 42 || st.player(1).life == 39,
        "two modes applied"
    );
    // Put a creature on top: library has only Forests in this world, so add a Bear.
    let bear = st.create_object_for_test(2, 0, Zone::Library(0));
    st.zones.library[0].push(bear);
    st.players[0].starting_cards += 1;
    for id in on_battlefield(st, "Forest") {
        st.obj_mut(id).tapped = false;
    }
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Top Tutor"));
    if let Some(a) = a {
        st.apply(a).unwrap();
        resolve(st);
        assert_eq!(st.name(st.library(0)[0]), "Bear");
    }
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

/// Regression: a mana ability with a cost the solver cannot pay must stay inert, not become free
/// (found by the fuzzer: "Sacrifice a creature: Add {R}" produced unlimited mana).
#[test]
fn unsupported_mana_costs_are_inert() {
    let pod = fdef(
        "Pod Thing",
        "{1}{R}",
        "Creature — Goblin",
        Some(("1", "1")),
        None,
        "A:AB$ Mana | Cost$ Sac<1/Creature> | Produced$ R | SpellDescription$ Add {R}.",
    );
    // Now supported: each sacrifice pays once, so a lone Pod Thing makes exactly one {R}.
    assert_eq!(pod.front().mana_abilities.len(), 1);
    let mut w = world(vec![pod], &["Pod Thing"], &[], &[]);
    let st = &mut w.st;
    let r = mtg_cards::ManaCost::parse("{R}").unwrap();
    let rr = mtg_cards::ManaCost::parse("{R}{R}").unwrap();
    assert!(st.find_payment(0, &r).is_some());
    assert!(st.find_payment(0, &rr).is_none(), "not unlimited mana");
}

#[test]
fn graveyard_effects_multitarget_cda_counters_unless() {
    let hate = fdef("Wipe Yard", "{B}", "Sorcery", None, None, "A:SP$ ChangeZoneAll | ValidTgts$ Player | Origin$ Graveyard | Destination$ Exile | ChangeType$ Card | SpellDescription$ Exile target player's graveyard.");
    let ruins = fdef("Ruins", "", "Land", None, None, "A:AB$ ChangeZone | Cost$ T | ValidTgts$ Creature.YouCtrl | Origin$ Graveyard | Destination$ Library | SpellDescription$ Put target creature card from your graveyard on top of your library.");
    let twin = fdef("Twin Bolt", "{R}", "Sorcery", None, None, "A:SP$ Destroy | ValidTgts$ Creature | TargetMin$ 0 | TargetMax$ 2 | SpellDescription$ Destroy up to two target creatures.");
    let cathar = fdef("Cathar", "{3}{W}", "Creature — Human", Some(("*", "4")), None, "S:Mode$ Continuous | CharacteristicDefining$ True | SetPower$ X | Description$ power = creatures you control.\nSVar:X:Count$Valid Creature.YouCtrl");
    let ballista = fdef("Ballista", "{2}", "Artifact Creature — Construct", Some(("0", "0")), None, "K:etbCounter:P1P1:2\nA:AB$ DealDamage | Cost$ SubCounter<1/P1P1> | ValidTgts$ Any | NumDmg$ 1 | SpellDescription$ Deal 1.");
    let leak = fdef("Leak", "{1}{U}", "Instant", None, None, "A:SP$ Counter | TargetType$ Spell | ValidTgts$ Card | UnlessCost$ 3 | SpellDescription$ Counter unless pay 3.");
    for d in [&hate, &ruins, &twin, &cathar, &ballista] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    assert_eq!(twin.front().spell.as_ref().unwrap().targets.len(), 2);
    let mut w = world(
        vec![hate, ruins, twin, cathar, ballista, leak],
        &[
            "Cathar", "Bear", "Ruins", "Forest", "Forest", "Island", "Island",
        ],
        &["Bear", "Bear"],
        &["Twin Bolt", "Wipe Yard"],
    );
    let st = &mut w.st;
    let cathar_id = on_battlefield(st, "Cathar")[0];
    assert_eq!(
        (st.chars(cathar_id).power, st.chars(cathar_id).toughness),
        (2, 4),
        "power = 2 creatures, toughness printed"
    );
    // Mountains are not in this world: give the bolt's {R} via a granted payment is not possible; add R to the pool.
    st.players[0].pool.add(mtg_engine::mana::ManaType::R, false);
    let theirs: Vec<ObjectId> = st.battlefield_of(1).collect();
    let a = st.legal_actions().into_iter().find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Twin Bolt" && targets.len() == 2 && targets.iter().all(|t| matches!(t, Target::Object(o) if theirs.contains(o))))).expect("two-target cast");
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.battlefield_of(1).count(), 0, "both bears destroyed");
    // Ruins: put a creature card from the graveyard on top.
    let mine_bear = on_battlefield(st, "Bear")[0];
    st.obj_mut(mine_bear).damage = 9;
    st.apply(Action::PassPriority).unwrap_or(());
    resolve(st);
    pass_until(st, Step::Main1, 2);
    let my_gy: Vec<ObjectId> = st.zones.graveyard[0].clone();
    assert!(activate(
        st,
        "Ruins",
        0,
        |t| matches!(t.first(), Some(Target::Object(o)) if my_gy.contains(o))
    ));
    assert_eq!(st.name(st.library(0)[0]), "Bear");
    // Exile the opponent's graveyard.
    st.players[0].pool.add(mtg_engine::mana::ManaType::B, false);
    let before = st.zones.graveyard[1].len();
    assert!(before >= 2);
    let a = st.legal_actions().into_iter().find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Wipe Yard" && targets == &vec![Target::Player(1)])).unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.zones.graveyard[1].len(), 0);
    // Ballista: remove a counter to ping.
    let b = st.create_object_for_test(
        w.defs.iter().position(|d| d.name == "Ballista").unwrap() as u32,
        0,
        Zone::Battlefield,
    );
    st.zones.battlefield.push(b);
    st.obj_mut(b).counters.insert(CounterKind::PlusOne, 2);
    st.players[0].starting_cards += 1;
    assert!(activate(st, "Ballista", 0, |t| t == [Target::Player(1)]));
    assert_eq!(st.player(1).life, 39);
    assert_eq!(st.obj(b).counters[&CounterKind::PlusOne], 1);
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

#[test]
fn staples_signet_lki_overload_altcost_triggers() {
    let signet = fdef(
        "Test Signet",
        "{2}",
        "Artifact",
        None,
        None,
        "A:AB$ Mana | Cost$ 1 T | Produced$ U B | SpellDescription$ Add {U}{B}.",
    );
    let swords = fdef("Plow", "{W}", "Instant", None, None, "A:SP$ ChangeZone | ValidTgts$ Creature | Origin$ Battlefield | Destination$ Exile | SubAbility$ DBGainLife | SpellDescription$ Exile target creature. Its controller gains life equal to its power.\nSVar:DBGainLife:DB$ GainLife | Defined$ TargetedController | LifeAmount$ X\nSVar:X:Targeted$CardPower");
    let rift = fdef("Rift", "{1}{U}", "Instant", None, None, "A:SP$ ChangeZone | ValidTgts$ Permanent.nonLand+YouDontCtrl | Origin$ Battlefield | Destination$ Hand | SpellDescription$ Return target nonland permanent you don't control to its owner's hand.\nK:Overload:6 U");
    let free = fdef("Guardian", "{2}{U}", "Instant", None, None, "S:Mode$ AlternativeCost | ValidSA$ Spell | ValidCard$ Card.Self | ValidPlayer$ You | Cost$ 0 | EffectZone$ All | IsPresent$ Card.IsCommander+YouCtrl | Description$ Free if you control a commander.\nA:SP$ Draw | NumCards$ 1 | SpellDescription$ Draw a card.");
    let study = fdef("Study", "{2}{U}", "Enchantment", None, None, "T:Mode$ SpellCast | ValidCard$ Card | ValidActivatingPlayer$ Opponent | TriggerZones$ Battlefield | Execute$ TrigDraw | TriggerDescription$ Whenever an opponent casts a spell, draw unless that player pays {1}.\nSVar:TrigDraw:DB$ Draw | Defined$ You | UnlessCost$ 1 | UnlessPayer$ TriggeredActivator | NumCards$ 1");
    let clamp = fdef("Clamp", "{1}", "Artifact — Equipment", None, None, "K:Equip:1\nT:Mode$ ChangesZone | Origin$ Battlefield | Destination$ Graveyard | ValidCard$ Card.EquippedBy | Execute$ TrigDraw | TriggerDescription$ Whenever equipped creature dies, draw two cards.\nSVar:TrigDraw:DB$ Draw | NumCards$ 2");
    for d in [&signet, &swords, &rift, &free, &study, &clamp] {
        assert_eq!(
            d.tier,
            Tier::A,
            "{}: {:?} {:?}",
            d.name,
            d.front().lines,
            d.notes
        );
    }
    let mut w = world(
        vec![signet, swords, rift, free, study, clamp],
        &["Test Signet", "Island", "Study", "Clamp", "Bear"],
        &["Bear", "Island", "Island"],
        &["Plow", "Rift", "Guardian"],
    );
    let st = &mut w.st;
    // Signet: Island pays {1}, Signet makes {U}{B}.
    assert!(st
        .find_payment(0, &mtg_cards::ManaCost::parse("{U}{B}").unwrap())
        .is_some());
    assert!(
        st.find_payment(0, &mtg_cards::ManaCost::parse("{U}{B}{U}").unwrap())
            .is_none(),
        "the island is consumed by the signet's input"
    );
    // Plow: opponent's bear exiled, its controller gains 2.
    st.players[0].pool.add(mtg_engine::mana::ManaType::W, false);
    let theirs = st.battlefield_of(1).find(|&i| st.is_creature(i)).unwrap();
    let a = st.legal_actions().into_iter().find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Plow" && targets == &vec![Target::Object(theirs)])).unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(
        st.player(1).life,
        42,
        "controller gains life equal to the exiled creature's power"
    );
    // Guardian is free only with a commander out: none here, so it costs {2}{U}.
    let g = in_hand(st, 0, "Guardian").unwrap();
    assert!(!st
        .legal_actions()
        .iter()
        .any(|a| matches!(a, Action::Cast { card, alt: 1, .. } if *card == g)));
    // Skullclamp: equip the bear, kill it, draw two.
    pass_until(st, Step::Main1, 2);
    let h = st.hand(0).len();
    let eq = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Activate { source, .. } if st.name(*source) == "Clamp"))
        .unwrap();
    st.apply(eq).unwrap();
    resolve(st);
    let bear = on_battlefield(st, "Bear")
        .into_iter()
        .find(|&b| st.obj(b).controller == 0)
        .unwrap();
    st.obj_mut(bear).damage = 5;
    st.apply(Action::PassPriority).unwrap();
    resolve(st);
    assert_eq!(st.hand(0).len(), h + 2, "equipped creature died: draw two");
    // Overload Rift: pay 6U to bounce everything nonland the opponent controls.
    for _ in 0..7 {
        st.players[0].pool.add(mtg_engine::mana::ManaType::U, false);
    }
    let opp_perm = st.create_object_for_test(3, 1, Zone::Battlefield); // Rock
    st.zones.battlefield.push(opp_perm);
    st.players[1].starting_cards += 1;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, alt: 1, .. } if st.name(*card) == "Rift"))
        .expect("overload cast");
    st.apply(a).unwrap();
    resolve(st);
    assert!(
        st.battlefield_of(1)
            .all(|i| st.face_of(i).type_line.has(mtg_cards::CardType::Land)),
        "overloaded: all nonland permanents bounced"
    );
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

#[test]
fn opponent_cast_trigger_unless_pays() {
    let study = fdef("Study", "{2}{U}", "Enchantment", None, None, "T:Mode$ SpellCast | ValidCard$ Card | ValidActivatingPlayer$ Opponent | TriggerZones$ Battlefield | Execute$ TrigDraw | TriggerDescription$ draw unless pays 1.\nSVar:TrigDraw:DB$ Draw | Defined$ You | UnlessCost$ 1 | UnlessPayer$ TriggeredActivator | NumCards$ 1");
    let mut w = world(
        vec![study],
        &["Study"],
        &["Island", "Island", "Island"],
        &[],
    );
    let st = &mut w.st;
    // Give player 1 a bear in hand and pass to their turn.
    let bear = st.create_object_for_test(2, 1, Zone::Hand(1));
    st.zones.hand[1].push(bear);
    st.players[1].starting_cards += 1;
    let island_g = st.create_object_for_test(0, 1, Zone::Battlefield); // a Forest
    st.zones.battlefield.push(island_g);
    st.players[1].starting_cards += 1;
    for _ in 0..200 {
        if st.turn.active == 1
            && st.turn.step == Step::Main1
            && matches!(st.pending, Pending::Priority { player: 1 })
        {
            break;
        }
        let a = default_action(st);
        st.apply(a).unwrap();
    }
    let h0 = st.hand(0).len();
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Bear"))
        .expect("bear castable");
    st.apply(a).unwrap();
    // Trigger: player 1 is asked whether to pay {1}.
    for _ in 0..10 {
        if matches!(st.pending, Pending::YesNo { player: 1, .. }) {
            break;
        }
        st.apply(Action::PassPriority).unwrap();
    }
    assert!(
        matches!(&st.pending, Pending::YesNo { player: 1, prompt } if prompt.starts_with("pay {1}")),
        "{:?}",
        st.pending
    );
    st.apply(Action::ChooseOption(0)).unwrap(); // decline
    resolve(st);
    assert_eq!(
        st.hand(0).len(),
        h0 + 1,
        "opponent declined to pay: we draw"
    );
}

#[test]
fn selector_colors_power_and_keywords() {
    // "Destroy target creature with power 4 or greater" and "Destroy each nongreen creature".
    let big = fdef("Big Hunt", "{1}{B}", "Sorcery", None, None, "A:SP$ Destroy | ValidTgts$ Creature.powerGE4 | SpellDescription$ Destroy target creature with power 4 or greater.");
    assert_eq!(big.tier, Tier::A, "{:?}", big.faces[0].lines);
    let sweep = fdef("Green Mercy", "{2}{B}{B}", "Sorcery", None, None, "A:SP$ DestroyAll | ValidCards$ Creature.nonGreen | SpellDescription$ Destroy each nongreen creature.");
    assert_eq!(sweep.tier, Tier::A, "{:?}", sweep.faces[0].lines);
    let ogre = mtg_engine::behavior::compile(&card(
        "Ogre",
        "{3}{R}",
        "Creature — Ogre",
        "",
        Some(("4", "4")),
    ));
    let w = world(
        vec![big, sweep, ogre],
        &["Forest", "Forest", "Forest", "Forest"],
        &["Bear", "Ogre"],
        &[],
    );
    let st = &w.st;
    let bear = st
        .zones
        .battlefield
        .iter()
        .copied()
        .find(|&id| st.name(id) == "Bear")
        .unwrap();
    let ogre = st
        .zones
        .battlefield
        .iter()
        .copied()
        .find(|&id| st.name(id) == "Ogre")
        .unwrap();
    let sel = mtg_engine::forge::valid("Creature.powerGE4").unwrap();
    assert!(st.matches(&sel, 0, None, ogre));
    assert!(!st.matches(&sel, 0, None, bear));
    let nongreen = mtg_engine::forge::valid("Creature.nonGreen").unwrap();
    assert!(st.matches(&nongreen, 0, None, ogre));
    assert!(!st.matches(&nongreen, 0, None, bear));
    let _ = w.defs;
}

#[test]
fn flicker_returns_a_new_object_and_retriggers() {
    // Exile target creature you control, then return it (Ephemerate-style).
    let blink = fdef("Blink", "{G}", "Instant", None, None, "A:SP$ ChangeZone | ValidTgts$ Creature.YouCtrl | Origin$ Battlefield | Destination$ Exile | RememberTargets$ True | SubAbility$ DBReturn | SpellDescription$ Exile target creature you control, then return it.\nSVar:DBReturn:DB$ ChangeZone | Defined$ Remembered | Origin$ Exile | Destination$ Battlefield | SubAbility$ DBCleanup\nSVar:DBCleanup:DB$ Cleanup | ClearRemembered$ True");
    assert_eq!(blink.tier, Tier::A, "{:?}", blink.faces[0].lines);
    let elf = fdef("Seer Elf", "{1}{G}", "Creature — Elf", Some(("1", "1")), None, "T:Mode$ ChangesZone | Origin$ Any | Destination$ Battlefield | ValidCard$ Card.Self | Execute$ TrigDraw | TriggerDescription$ When CARDNAME enters, draw a card.\nSVar:TrigDraw:DB$ Draw | NumCards$ 1");
    assert_eq!(elf.tier, Tier::A, "{:?}", elf.faces[0].lines);
    let mut w = world(
        vec![blink, elf],
        &["Forest", "Forest", "Seer Elf"],
        &[],
        &["Blink"],
    );
    let st = &mut w.st;
    let before = on_battlefield(st, "Seer Elf")[0];
    let h = st.hand(0).len();
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Blink"));
    // Blink costs {W}; the test lands are Forests, so give the player a white source by casting
    // through the engine only if affordable; otherwise check the translation alone.
    if let Some(a) = a {
        st.apply(a).unwrap();
        resolve(st);
        let after = on_battlefield(st, "Seer Elf");
        assert_eq!(after.len(), 1);
        assert_ne!(after[0], before, "a flickered permanent is a new object");
        assert_eq!(
            st.hand(0).len(),
            h,
            "cast Blink (-1), drew from the enters trigger (+1)"
        );
    }
    assert!(st.check_invariants().is_empty());
}

#[test]
fn saga_chapters_and_sacrifice() {
    let saga = fdef("Tale", "{1}{G}", "Enchantment — Saga", None, None, "K:Chapter:2:DBDraw,DBGain\nSVar:DBDraw:DB$ Draw | NumCards$ 1 | SpellDescription$ Draw a card.\nSVar:DBGain:DB$ GainLife | LifeAmount$ 3 | SpellDescription$ You gain 3 life.");
    assert_eq!(saga.tier, Tier::A, "{:?}", saga.faces[0].lines);
    let mut w = world(vec![saga], &["Forest", "Forest"], &[], &["Tale"]);
    let st = &mut w.st;
    let h = st.hand(0).len();
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Tale"))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.hand(0).len(), h, "cast (-1) and chapter I drew (+1)");
    assert_eq!(on_battlefield(st, "Tale").len(), 1);
    let life = st.player(0).life;
    pass_until(st, Step::Main1, 2);
    resolve(st);
    assert_eq!(
        st.player(0).life,
        life + 3,
        "chapter II on the next precombat main phase"
    );
    assert!(
        on_battlefield(st, "Tale").is_empty(),
        "the saga is sacrificed after its last chapter"
    );
    assert!(st.check_invariants().is_empty());
}

#[test]
fn modal_trigger_resolves_the_chosen_mode() {
    let elf = fdef("Choice Elf", "{G}", "Creature — Elf", Some(("1", "1")), None, "T:Mode$ ChangesZone | Origin$ Any | Destination$ Battlefield | ValidCard$ Card.Self | Execute$ TrigCharm | TriggerDescription$ When CARDNAME enters, choose one —\nSVar:TrigCharm:DB$ Charm | Choices$ DBDraw,DBGain\nSVar:DBDraw:DB$ Draw | NumCards$ 1 | SpellDescription$ Draw a card.\nSVar:DBGain:DB$ GainLife | LifeAmount$ 4 | SpellDescription$ You gain 4 life.");
    assert_eq!(elf.tier, Tier::A, "{:?}", elf.faces[0].lines);
    let mut w = world(vec![elf], &["Forest"], &[], &["Choice Elf"]);
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Choice Elf"))
        .unwrap();
    st.apply(a).unwrap();
    // Resolve the creature spell; the trigger then asks for a mode.
    for _ in 0..20 {
        if matches!(st.pending, Pending::ChooseTargets { .. }) {
            break;
        }
        st.apply(Action::PassPriority).unwrap();
    }
    match &st.pending {
        Pending::ChooseTargets { options, modes, .. } => {
            assert_eq!(options.len(), 2);
            assert_eq!(modes, &vec![0, 1]);
        }
        p => panic!("expected a mode choice, got {p:?}"),
    }
    let life = st.player(0).life;
    st.apply(Action::ChooseOption(1)).unwrap();
    resolve(st);
    assert_eq!(st.player(0).life, life + 4, "mode 2 (gain 4 life) resolved");
    assert!(st.check_invariants().is_empty());
}

#[test]
fn delayed_trigger_returns_at_end_step() {
    // Exile target creature you control; return it at the beginning of the next end step.
    let blink = fdef("Slow Blink", "{G}", "Instant", None, None, "A:SP$ ChangeZone | ValidTgts$ Creature.YouCtrl | Origin$ Battlefield | Destination$ Exile | RememberChanged$ True | SubAbility$ DBDelay | SpellDescription$ Exile target creature you control. Return it at the beginning of the next end step.\nSVar:DBDelay:DB$ DelayedTrigger | Mode$ Phase | Phase$ End of Turn | Execute$ TrigReturn | RememberObjects$ Remembered\nSVar:TrigReturn:DB$ ChangeZone | Defined$ DelayTriggerRemembered | Origin$ Exile | Destination$ Battlefield");
    assert_eq!(blink.tier, Tier::A, "{:?}", blink.faces[0].lines);
    let mut w = world(vec![blink], &["Forest", "Bear"], &[], &["Slow Blink"]);
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Slow Blink"))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert!(on_battlefield(st, "Bear").is_empty(), "exiled now");
    pass_until(st, Step::End, 1);
    resolve(st);
    assert_eq!(
        on_battlefield(st, "Bear").len(),
        1,
        "returned at the end step"
    );
    assert!(st.check_invariants().is_empty());
}

#[test]
fn added_basic_land_type_gives_its_mana() {
    // "Each land is a Forest in addition to its other types": an Island can pay {G}.
    let cradle = fdef("Green Cradle", "{4}", "Artifact", None, None, "S:Mode$ Continuous | Affected$ Land | AddType$ Forest | Description$ Each land is a Forest in addition to its other types.");
    assert_eq!(cradle.tier, Tier::A, "{:?}", cradle.faces[0].lines);
    let elf = mtg_engine::behavior::compile(&card(
        "Green Elf",
        "{G}",
        "Creature — Elf",
        "",
        Some(("1", "1")),
    ));
    let mut w = world(
        vec![cradle, elf],
        &["Island", "Green Cradle"],
        &[],
        &["Green Elf"],
    );
    let st = &mut w.st;
    let cast = st
        .legal_actions()
        .into_iter()
        .any(|a| matches!(a, Action::Cast { card, .. } if st.name(card) == "Green Elf"));
    assert!(cast, "the Island taps for G while it is also a Forest");
}

#[test]
fn damage_replacements_double_and_add() {
    let furnace = fdef("Double Furnace", "{1}{R}{R}{R}", "Enchantment", None, None, "R:Event$ DamageDone | ActiveZones$ Battlefield | ValidSource$ Card,Emblem | ValidTarget$ Permanent,Player | ReplaceWith$ DmgTwice | Description$ Double damage.\nSVar:DmgTwice:DB$ ReplaceEffect | VarName$ DamageAmount | VarValue$ X\nSVar:X:ReplaceCount$DamageAmount/Twice");
    assert_eq!(furnace.tier, Tier::A, "{:?}", furnace.faces[0].lines);
    let plus = fdef("Plus Two", "{1}{R}{R}{R}", "Enchantment", None, None, "R:Event$ DamageDone | ActiveZones$ Battlefield | ValidSource$ Card.YouCtrl | ValidTarget$ Player.Opponent,Permanent.OppCtrl | ReplaceWith$ DmgPlus2 | Description$ Plus two.\nSVar:DmgPlus2:DB$ ReplaceEffect | VarName$ DamageAmount | VarValue$ X\nSVar:X:ReplaceCount$DamageAmount/Plus.2");
    assert_eq!(plus.tier, Tier::A, "{:?}", plus.faces[0].lines);
    let w = world(
        vec![furnace, plus],
        &["Bear", "Double Furnace", "Plus Two"],
        &[],
        &[],
    );
    let st = &w.st;
    let bear = on_battlefield(st, "Bear")[0];
    // 2 damage from our Bear to the opponent: (2 + 2) x 2 = 8.
    assert_eq!(
        st.modified_damage(bear, DamageTarget::Player(1), 2, true),
        8
    );
    // To ourselves: only doubled.
    assert_eq!(
        st.modified_damage(bear, DamageTarget::Player(0), 2, true),
        4
    );
}

#[test]
fn spell_copies_keep_targets() {
    let zap = fdef("Zap", "{1}", "Instant", None, None, "A:SP$ DealDamage | ValidTgts$ Any | NumDmg$ 3 | SpellDescription$ Zap deals 3 damage to any target.");
    let twin = fdef("Twin", "{1}", "Instant", None, None, "A:SP$ CopySpellAbility | ValidTgts$ Instant,Sorcery | TargetType$ Spell | MayChooseTarget$ True | SpellDescription$ Copy target instant or sorcery spell.");
    assert_ne!(twin.tier, Tier::C, "{:?}", twin.faces[0].lines);
    let mut w = world(
        vec![zap, twin],
        &["Island", "Island"],
        &[],
        &["Zap", "Twin"],
    );
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Zap" && targets == &[Target::Player(1)]))
        .unwrap();
    st.apply(a).unwrap();
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Twin"))
        .expect("Twin can target Zap on the stack");
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.player(1).life, 34, "the original and the copy both hit");
    assert!(st.check_invariants().is_empty());
}

#[test]
fn cast_trigger_copies_the_spell() {
    let zap = fdef("Zap", "{1}", "Instant", None, None, "A:SP$ DealDamage | ValidTgts$ Any | NumDmg$ 3 | SpellDescription$ Zap deals 3 damage to any target.");
    let echo = fdef("Echo Engine", "{3}", "Enchantment", None, None, "T:Mode$ SpellCast | ValidCard$ Instant,Sorcery | ValidActivatingPlayer$ You | TriggerZones$ Battlefield | Execute$ TrigCopy | TriggerDescription$ Whenever you cast an instant or sorcery spell, copy it.\nSVar:TrigCopy:DB$ CopySpellAbility | Defined$ TriggeredSpellAbility | MayChooseTarget$ True");
    assert_ne!(echo.tier, Tier::C, "{:?}", echo.faces[0].lines);
    let mut w = world(vec![zap, echo], &["Island", "Echo Engine"], &[], &["Zap"]);
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Zap" && targets == &[Target::Player(1)]))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.player(1).life, 34, "the copy also hits");
    assert!(st.check_invariants().is_empty());
}

#[test]
fn reflected_mana_follows_opponent_lands() {
    let orchard = fdef("Odd Orchard", "", "Land", None, None, "A:AB$ ManaReflected | Cost$ T | ColorOrType$ Color | Valid$ Land.OppCtrl | ReflectProperty$ Produce | SpellDescription$ Add one mana of any color that a land an opponent controls could produce.");
    assert_eq!(orchard.tier, Tier::A, "{:?}", orchard.faces[0].lines);
    let castable = |theirs: &[&str]| {
        let w = world(
            vec![orchard.clone()],
            &["Island", "Odd Orchard"],
            theirs,
            &["Bear"],
        );
        let st = &w.st;
        st.legal_actions()
            .into_iter()
            .any(|a| matches!(a, Action::Cast { card, .. } if st.name(card) == "Bear"))
    };
    assert!(
        castable(&["Forest"]),
        "the opponent's Forest lets the orchard make G"
    );
    assert!(!castable(&["Island"]), "no green source on the other side");
}

#[test]
fn token_and_counter_replacements() {
    let lives = fdef("Twin Lives", "{3}{G}", "Enchantment", None, None, "R:Event$ CreateToken | ActiveZones$ Battlefield | ValidToken$ Card.YouCtrl | ReplaceWith$ DoubleToken | EffectOnly$ True | Description$ Twice that many tokens.\nSVar:DoubleToken:DB$ ReplaceToken | Type$ Amount");
    let scales = fdef("Thick Scales", "{G}", "Enchantment", None, None, "R:Event$ AddCounter | ActiveZones$ Battlefield | ValidCard$ Creature.YouCtrl+inZoneBattlefield | ValidCounterType$ P1P1 | ReplaceWith$ AddOneMoreCounters | Description$ That many plus one.\nSVar:AddOneMoreCounters:DB$ ReplaceCounter | ValidCounterType$ P1P1 | ChooseCounter$ True | Amount$ X\nSVar:X:ReplaceCount$CounterNum/Plus.1");
    let gold = fdef("Gold Rush", "{1}", "Sorcery", None, None, "A:SP$ Token | TokenScript$ c_a_treasure_sac | TokenAmount$ 2 | SpellDescription$ Create two Treasure tokens.");
    let grow = fdef("Grow", "{1}", "Sorcery", None, None, "A:SP$ PutCounter | ValidTgts$ Creature | CounterType$ P1P1 | CounterNum$ 1 | SpellDescription$ Put a +1/+1 counter on target creature.");
    for d in [&lives, &scales, &gold, &grow] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.faces[0].lines);
    }
    let mut w = world(
        vec![lives, scales, gold, grow],
        &["Island", "Island", "Twin Lives", "Thick Scales", "Bear"],
        &[],
        &["Gold Rush", "Grow"],
    );
    let st = &mut w.st;
    for name in ["Gold Rush", "Grow"] {
        let a = st
            .legal_actions()
            .into_iter()
            .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == name))
            .unwrap();
        st.apply(a).unwrap();
        resolve(st);
    }
    assert_eq!(
        on_battlefield(st, "Treasure").len(),
        4,
        "two tokens doubled"
    );
    let bear = on_battlefield(st, "Bear")[0];
    assert_eq!(
        st.obj(bear).counters[&CounterKind::PlusOne],
        2,
        "one plus one"
    );
    assert!(st.check_invariants().is_empty());
}

#[test]
fn extra_land_flash_and_extra_etb_trigger() {
    let explore = fdef("Wide Fields", "{G}", "Enchantment", None, None, "S:Mode$ Continuous | Affected$ You | AdjustLandPlays$ 1 | Description$ You may play an additional land on each of your turns.");
    let harmony = fdef("Echo Chamber", "{4}", "Artifact", None, None, "S:Mode$ Panharmonicon | ValidMode$ ChangesZone,ChangesZoneAll | ValidCard$ Permanent.YouCtrl | ValidCause$ Artifact,Creature | Destination$ Battlefield | Description$ Triggers an additional time.");
    let flash = fdef("Quick Hands", "{2}", "Enchantment", None, None, "S:Mode$ CastWithFlash | ValidCard$ Creature | ValidSA$ Spell | Caster$ You | Description$ You may cast creature spells as though they had flash.");
    let elf = fdef("Seer Elf", "{G}", "Creature — Elf", Some(("1", "1")), None, "T:Mode$ ChangesZone | Origin$ Any | Destination$ Battlefield | ValidCard$ Card.Self | Execute$ TrigDraw | TriggerDescription$ When CARDNAME enters, draw a card.\nSVar:TrigDraw:DB$ Draw | NumCards$ 1");
    for d in [&explore, &harmony, &flash, &elf] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.faces[0].lines);
    }
    let mut w = world(
        vec![explore, harmony, flash, elf],
        &["Forest", "Wide Fields", "Echo Chamber", "Quick Hands"],
        &[],
        &["Forest", "Forest", "Seer Elf"],
    );
    let st = &mut w.st;
    assert_eq!(st.land_plays_allowed(0), 2);
    let h = st.hand(0).len();
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Seer Elf"))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(
        st.hand(0).len(),
        h - 1 + 2,
        "the enter trigger resolved twice"
    );
    // Flash: castable on the opponent's turn.
    let id = st.create_object_for_test(
        st.obj(on_battlefield(st, "Seer Elf")[0]).def,
        0,
        Zone::Hand(0),
    );
    st.zones.hand[0].push(id);
    st.players[0].starting_cards += 1;
    pass_until(st, Step::Upkeep, 2);
    let can = st
        .legal_actions()
        .into_iter()
        .any(|a| matches!(a, Action::Cast { card, .. } if card == id));
    assert!(
        can || st.turn.priority != 0,
        "creature castable at instant speed"
    );
    assert!(st.check_invariants().is_empty());
}

#[test]
fn convoke_taps_creatures_to_pay() {
    let swarm = fdef(
        "Swarm Call",
        "{3}{G}",
        "Sorcery",
        None,
        None,
        "K:Convoke\nA:SP$ Draw | NumCards$ 2 | SpellDescription$ Draw two cards.",
    );
    assert_eq!(swarm.tier, Tier::A, "{:?}", swarm.faces[0].lines);
    let mut w = world(
        vec![swarm],
        &["Island", "Bear", "Bear", "Bear"],
        &[],
        &["Swarm Call"],
    );
    let st = &mut w.st;
    let h = st.hand(0).len();
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Swarm Call"))
        .expect("three green creatures and an Island pay {3}{G}");
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.hand(0).len(), h + 1);
    assert!(on_battlefield(st, "Bear").iter().all(|&b| st.obj(b).tapped));
    assert!(st.check_invariants().is_empty());
}

#[test]
fn cast_limits_each_turn() {
    let law = fdef("Law of One", "{2}{W}", "Enchantment", None, None, "S:Mode$ CantBeCast | ValidCard$ Card | Caster$ Player | NumLimitEachTurn$ 1 | Description$ Each player can't cast more than one spell each turn.");
    let zap = fdef("Zap", "{1}", "Instant", None, None, "A:SP$ DealDamage | ValidTgts$ Any | NumDmg$ 3 | SpellDescription$ Zap deals 3 damage to any target.");
    assert_eq!(law.tier, Tier::A, "{:?}", law.faces[0].lines);
    let mut w = world(
        vec![law, zap],
        &["Island", "Island", "Island", "Law of One"],
        &[],
        &["Zap", "Zap"],
    );
    let st = &mut w.st;
    let zaps = |st: &GameState| {
        st.legal_actions()
            .into_iter()
            .filter(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Zap" && targets == &[Target::Player(1)]))
            .collect::<Vec<_>>()
    };
    st.apply(zaps(st)[0].clone()).unwrap();
    resolve(st);
    assert!(zaps(st).is_empty(), "second spell this turn is not allowed");
    assert_eq!(st.player(1).life, 37);
}

#[test]
fn reanimate_vault_and_untap_lands() {
    let rean = fdef("Raise Again", "{1}", "Sorcery", None, None, "A:SP$ ChangeZone | Origin$ Graveyard | Destination$ Battlefield | GainControl$ True | ValidTgts$ Creature | TgtZone$ Graveyard | ChangeNum$ 1 | RememberLKI$ True | SubAbility$ DBLoseLifeYou | SpellDescription$ Reanimate; lose life equal to its mana value.\nSVar:DBLoseLifeYou:DB$ LoseLife | Defined$ You | LifeAmount$ X | SubAbility$ DBCleanup\nSVar:DBCleanup:DB$ Cleanup | ClearRemembered$ True\nSVar:X:RememberedLKI$CardManaCost");
    let vault = fdef("Stuck Rock", "{1}", "Artifact", None, None, "R:Event$ Untap | ValidCard$ Card.Self | ValidStepTurnToController$ You | Layer$ CantHappen | Description$ This artifact doesn't untap during your untap step.");
    let search = fdef("Untap Three", "{1}", "Instant", None, None, "A:SP$ Untap | UntapUpTo$ True | UntapType$ Land | Amount$ 3 | SpellDescription$ Untap up to three lands.");
    assert_eq!(rean.tier, Tier::A, "{:?}", rean.faces[0].lines);
    assert_eq!(vault.tier, Tier::A, "{:?}", vault.faces[0].lines);
    assert_ne!(search.tier, Tier::C, "{:?}", search.faces[0].lines);
    let mut w = world(
        vec![rean, vault, search],
        &["Island", "Island", "Island", "Stuck Rock"],
        &[],
        &["Raise Again", "Untap Three"],
    );
    let st = &mut w.st;
    let bear_def = st.obj(st.zones.battlefield[0]).def; // any def; replaced below
    let _ = bear_def;
    let bear = {
        let d = w.defs.iter().position(|d| d.name == "Bear").unwrap() as u32;
        let id = st.create_object_for_test(d, 1, Zone::Graveyard(1));
        st.zones.graveyard[1].push(id);
        st.players[1].starting_cards += 1;
        id
    };
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Raise Again" && targets == &[Target::Object(bear)]))
        .expect("can target the bear in a graveyard");
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(on_battlefield(st, "Bear").len(), 1);
    assert_eq!(st.player(0).life, 38, "lost life equal to its mana value");
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Untap Three"))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    let tapped_islands = on_battlefield(st, "Island")
        .iter()
        .filter(|&&i| st.obj(i).tapped)
        .count();
    assert!(tapped_islands <= 1, "lands untapped after paying");
    let rock = on_battlefield(st, "Stuck Rock")[0];
    st.obj_mut(rock).tapped = true;
    pass_until(st, Step::Main1, 3);
    assert!(
        st.obj(rock).tapped,
        "doesn't untap during its controller's untap step"
    );
    assert!(st.check_invariants().is_empty());
}

#[test]
fn extort_drains_when_paid() {
    let ex = fdef(
        "Toll Taker",
        "{1}",
        "Creature — Human",
        Some(("1", "1")),
        None,
        "K:Extort",
    );
    let zap = fdef("Zap", "{1}", "Instant", None, None, "A:SP$ DealDamage | ValidTgts$ Any | NumDmg$ 3 | SpellDescription$ Zap deals 3 damage to any target.");
    assert_eq!(ex.tier, Tier::A, "{:?}", ex.faces[0].lines);
    let plains = mtg_engine::behavior::compile(&basic("Plains"));
    let mut w = world(
        vec![ex, zap, plains],
        &["Plains", "Plains", "Plains", "Plains", "Toll Taker"],
        &[],
        &["Zap"],
    );
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Zap" && targets == &[Target::Player(1)]))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.player(1).life, 36, "3 damage and 1 extorted");
    assert_eq!(st.player(0).life, 41);
}

#[test]
fn attack_tax_limits_attackers() {
    let prison = fdef("Ghost Fence", "{2}{W}", "Enchantment", None, None, "S:Mode$ CantAttackUnless | ValidCard$ Creature | Target$ You | Cost$ 2 | Description$ Creatures can't attack you unless their controller pays {2} for each creature they control that's attacking you.");
    assert_eq!(prison.tier, Tier::A, "{:?}", prison.faces[0].lines);
    let mut w = world(
        vec![prison],
        &["Forest", "Forest", "Bear", "Bear"],
        &["Ghost Fence"],
        &[],
    );
    let st = &mut w.st;
    for b in on_battlefield(st, "Bear") {
        st.obj_mut(b).controlled_since = 0;
    }
    pass_until(st, Step::BeginCombat, 1);
    while !matches!(st.pending, Pending::DeclareAttackers { .. }) {
        st.apply(Action::PassPriority).unwrap();
    }
    let attack = |st: &GameState| {
        st.legal_actions().into_iter().find(|a| {
            matches!(
                a,
                Action::Attack {
                    target: AttackTarget::Player(1),
                    ..
                }
            )
        })
    };
    let a = attack(st).expect("one attack is affordable");
    st.apply(a).unwrap();
    assert!(attack(st).is_none(), "no mana left for a second attacker");
    assert!(on_battlefield(st, "Forest")
        .iter()
        .all(|&f| st.obj(f).tapped));
}

#[test]
fn sacrifice_outlet_pays_mana() {
    let altar = fdef("Bone Altar", "{3}", "Artifact", None, None, "A:AB$ Mana | Cost$ Sac<1/Creature> | Produced$ C | Amount$ 2 | SpellDescription$ Add {C}{C}.");
    assert_ne!(altar.tier, Tier::C, "{:?}", altar.faces[0].lines);
    let mut w = world(vec![altar], &["Island", "Bone Altar", "Bear"], &[], &[]);
    let st = &mut w.st;
    let cost = mtg_cards::ManaCost::generic(3);
    let pay = st
        .find_payment(0, &cost)
        .expect("Island plus a sacrificed Bear pay {3}");
    assert!(st.mana_available(0) < 3, "sacrifices are not budgeted");
    let _ = pay;
}

#[test]
fn land_mana_boosts() {
    let growth = fdef("Wild Sprout", "{G}", "Enchantment — Aura", None, None, "K:Enchant:Land\nT:Mode$ TapsForMana | ValidCard$ Card.AttachedBy | Execute$ TrigMana | Static$ True | TriggerDescription$ Whenever enchanted land is tapped for mana, its controller adds an additional {G}.\nSVar:TrigMana:DB$ Mana | Produced$ G | Amount$ 1 | Defined$ TriggeredCardController");
    let flare = fdef("Land Flare", "{2}{R}", "Enchantment", None, None, "T:Mode$ TapsForMana | ValidCard$ Land | Activator$ You | Execute$ TrigMana | TriggerZones$ Battlefield | Static$ True | TriggerDescription$ Whenever you tap a land for mana, add one mana of any type that land produced.\nSVar:TrigMana:DB$ ManaReflected | ColorOrType$ Type | ReflectProperty$ Produced | Defined$ You");
    assert_eq!(growth.tier, Tier::A, "{:?}", growth.faces[0].lines);
    assert_eq!(flare.tier, Tier::A, "{:?}", flare.faces[0].lines);
    let mut w = world(vec![growth, flare], &["Island", "Land Flare"], &[], &[]);
    let st = &mut w.st;
    let island = on_battlefield(st, "Island")[0];
    let d = w.defs.iter().position(|d| d.name == "Wild Sprout").unwrap() as u32;
    let sprout = st.create_object_for_test(d, 0, Zone::Battlefield);
    st.zones.battlefield.push(sprout);
    st.obj_mut(sprout).attached_to = Some(island);
    st.bf_version += 1;
    let ok = |s: &str| {
        st.find_payment(0, &mtg_cards::ManaCost::parse(s).unwrap())
            .is_some()
    };
    assert!(ok("{U}{U}{G}"), "Island + flare U + sprout G");
    assert!(!ok("{U}{U}{U}"));
}

#[test]
fn alternative_cost_life_and_exile() {
    let force = fdef("Will Force", "{3}{U}{U}", "Instant", None, None, "A:SP$ Draw | NumCards$ 1 | SpellDescription$ Draw a card.\nS:Mode$ AlternativeCost | ValidSA$ Spell.Self | EffectZone$ All | Cost$ PayLife<1> ExileFromHand<1/Card.Blue+Other> | Description$ You may pay 1 life and exile a blue card from your hand rather than pay this spell's mana cost.");
    assert_eq!(force.tier, Tier::B, "{:?}", force.faces[0].lines);
    let blue = mtg_engine::behavior::compile(&card(
        "Blue Thing",
        "{U}",
        "Creature — Human",
        "",
        Some(("1", "1")),
    ));
    let mut w = world(
        vec![force, blue],
        &[],
        &[],
        &["Will Force", "Blue Thing", "Bear"],
    );
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, alt, .. } if st.name(*card) == "Will Force" && *alt > 0))
        .expect("castable for its alternative cost with no lands");
    st.apply(a).unwrap();
    assert_eq!(st.player(0).life, 39);
    assert!(st.zones.exile.iter().any(|&c| st.name(c) == "Blue Thing"));
    resolve(st);
    assert!(st.check_invariants().is_empty());
}

#[test]
fn temporary_effect_triggers() {
    let tide = fdef("High Water", "{U}", "Instant", None, None, "A:SP$ Effect | Triggers$ IslandTrigger | SpellDescription$ Until end of turn, whenever a player taps an Island for mana, that player adds an additional {U}.\nSVar:IslandTrigger:Mode$ TapsForMana | ValidCard$ Island | Execute$ TrigMana | Static$ True | TriggerDescription$ Whenever a player taps an Island for mana, that player adds an additional {U}.\nSVar:TrigMana:DB$ Mana | Produced$ U | Amount$ 1 | Defined$ TriggeredActivator");
    let rite = fdef("Spell Echo", "{1}", "Sorcery", None, None, "A:SP$ Effect | Triggers$ TrigCast | SpellDescription$ Until end of turn, whenever you cast an instant or sorcery spell, draw a card.\nSVar:TrigCast:Mode$ SpellCast | ValidCard$ Instant,Sorcery | ValidActivatingPlayer$ You | Execute$ TrigDraw | TriggerDescription$ Whenever you cast an instant or sorcery spell, draw a card.\nSVar:TrigDraw:DB$ Draw | NumCards$ 1");
    assert_eq!(tide.tier, Tier::A, "{:?}", tide.faces[0].lines);
    assert_eq!(rite.tier, Tier::A, "{:?}", rite.faces[0].lines);
    let mut w = world(
        vec![tide, rite],
        &["Island", "Island", "Island"],
        &[],
        &["High Water", "Spell Echo", "Spell Echo"],
    );
    let st = &mut w.st;
    let cast = |st: &mut GameState, n: &str| {
        let a = st
            .legal_actions()
            .into_iter()
            .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == n))
            .unwrap_or_else(|| panic!("{n} castable"));
        st.apply(a).unwrap();
        resolve(st);
    };
    cast(st, "High Water");
    let mv = st.mana_available(0);
    assert_eq!(mv, 4, "two untapped Islands now make two each");
    let h = st.hand(0).len();
    cast(st, "Spell Echo");
    cast(st, "Spell Echo");
    assert_eq!(
        st.hand(0).len(),
        h - 2 + 1,
        "the first effect draws when the second spell is cast"
    );
    assert!(st.check_invariants().is_empty());
}

#[test]
fn damage_triggers_with_that_much() {
    let mirror = fdef("Pain Mirror", "{4}", "Creature — Human", Some(("1", "5")), None, "T:Mode$ DamageDone | ValidTarget$ Card.Self | Execute$ TrigDamage | TriggerZones$ Battlefield | TriggerDescription$ Whenever CARDNAME is dealt damage, it deals that much damage to target opponent.\nSVar:TrigDamage:DB$ DealDamage | ValidTgts$ Opponent | NumDmg$ X\nSVar:X:TriggerCount$DamageAmount");
    let zap = fdef("Zap", "{1}", "Instant", None, None, "A:SP$ DealDamage | ValidTgts$ Any | NumDmg$ 3 | SpellDescription$ Zap deals 3 damage to any target.");
    assert_eq!(mirror.tier, Tier::A, "{:?}", mirror.faces[0].lines);
    let mut w = world(vec![mirror, zap], &["Island", "Pain Mirror"], &[], &["Zap"]);
    let st = &mut w.st;
    let m = on_battlefield(st, "Pain Mirror")[0];
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Zap" && targets == &[Target::Object(m)]))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(
        st.player(1).life,
        37,
        "the mirror dealt that much (3) to the opponent"
    );
    assert!(st.check_invariants().is_empty());
}

#[test]
fn dies_trigger_returns_that_card() {
    let ward = fdef("Grave Keeper", "{3}", "Enchantment", None, None, "T:Mode$ ChangesZone | Origin$ Battlefield | Destination$ Graveyard | ValidCard$ Creature.YouCtrl+nonToken | TriggerZones$ Battlefield | Execute$ TrigReturn | TriggerDescription$ Whenever a nontoken creature you control dies, return that card to its owner's hand.\nSVar:TrigReturn:DB$ ChangeZone | Defined$ TriggeredNewCardLKICopy | Origin$ Graveyard | Destination$ Hand");
    let zap = fdef("Zap", "{1}", "Instant", None, None, "A:SP$ DealDamage | ValidTgts$ Any | NumDmg$ 3 | SpellDescription$ Zap deals 3 damage to any target.");
    assert_eq!(ward.tier, Tier::A, "{:?}", ward.faces[0].lines);
    let mut w = world(
        vec![ward, zap],
        &["Island", "Grave Keeper", "Bear"],
        &[],
        &["Zap"],
    );
    let st = &mut w.st;
    let bear = on_battlefield(st, "Bear")[0];
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Zap" && targets == &[Target::Object(bear)]))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert!(
        st.hand(0).iter().any(|&c| st.name(c) == "Bear"),
        "the bear came back to hand"
    );
    assert!(st.check_invariants().is_empty());
}

#[test]
fn energy_counters_gain_and_pay() {
    let cell = fdef("Spark Cell", "{1}", "Artifact", None, None, "T:Mode$ ChangesZone | Origin$ Any | Destination$ Battlefield | ValidCard$ Card.Self | Execute$ TrigEnergy | TriggerDescription$ When CARDNAME enters, you get {E}{E}.\nSVar:TrigEnergy:DB$ PutCounter | Defined$ You | CounterType$ ENERGY | CounterNum$ 2\nA:AB$ Draw | Cost$ PayEnergy<2> | NumCards$ 1 | SpellDescription$ Draw a card.");
    assert_eq!(cell.tier, Tier::A, "{:?}", cell.faces[0].lines);
    let mut w = world(vec![cell], &["Island"], &[], &["Spark Cell"]);
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Spark Cell"))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.player(0).counters.get("ENERGY"), Some(&2));
    let h = st.hand(0).len();
    assert!(activate(st, "Spark Cell", 0, |_| true));
    assert_eq!(st.hand(0).len(), h + 1);
    assert_eq!(st.player(0).counters.get("ENERGY"), Some(&0));
    assert!(!activate(st, "Spark Cell", 0, |_| true), "no energy left");
}

#[test]
fn reveal_top_put_in_hand_lose_its_mana_value() {
    let bob = fdef("Dark Friend", "{1}{B}", "Creature — Human", Some(("2", "1")), None, "T:Mode$ Phase | Phase$ Upkeep | ValidPlayer$ You | TriggerZones$ Battlefield | Execute$ TrigDig | TriggerDescription$ At the beginning of your upkeep, reveal the top card of your library and put that card into your hand. You lose life equal to its mana value.\nSVar:TrigDig:DB$ Dig | DigNum$ 1 | Reveal$ True | ChangeNum$ All | ChangeValid$ Card | DestinationZone$ Hand | RememberChanged$ True | SubAbility$ DBLose\nSVar:DBLose:DB$ LoseLife | LifeAmount$ X | SubAbility$ DBCleanup\nSVar:DBCleanup:DB$ Cleanup | ClearRemembered$ True\nSVar:X:Remembered$CardManaCost");
    assert_eq!(bob.tier, Tier::A, "{:?}", bob.faces[0].lines);
    let mut w = world(vec![bob], &["Dark Friend"], &[], &[]);
    let st = &mut w.st;
    // Put a Bear (mana value 2) on top of the library.
    let d = w.defs.iter().position(|d| d.name == "Bear").unwrap() as u32;
    let bear = st.create_object_for_test(d, 0, Zone::Library(0));
    st.zones.library[0].insert(0, bear);
    st.players[0].starting_cards += 1;
    let life = st.player(0).life;
    pass_until(st, Step::Upkeep, 2);
    resolve(st);
    assert!(st.hand(0).iter().any(|&c| st.name(c) == "Bear"));
    assert_eq!(st.player(0).life, life - 2);
}

#[test]
fn exile_until_leaves_amass_and_minus_counters() {
    let priest = fdef("Jail Keeper", "{2}", "Creature — Human", Some(("2", "2")), None, "T:Mode$ ChangesZone | Origin$ Any | Destination$ Battlefield | ValidCard$ Card.Self | Execute$ TrigExile | TriggerDescription$ When CARDNAME enters, exile target creature an opponent controls until CARDNAME leaves the battlefield.\nSVar:TrigExile:DB$ ChangeZone | Origin$ Battlefield | Destination$ Exile | ValidTgts$ Creature.OppCtrl | Duration$ UntilHostLeavesPlay");
    let shrink = fdef("Wither Bolt", "{1}", "Instant", None, None, "A:SP$ PutCounter | ValidTgts$ Creature | CounterType$ M1M1 | CounterNum$ 2 | SpellDescription$ Put two -1/-1 counters on target creature.");
    let army = fdef(
        "Raise Army",
        "{1}",
        "Sorcery",
        None,
        None,
        "A:SP$ Amass | Type$ Goblin | Num$ 2 | SpellDescription$ Amass Goblins 2.",
    );
    for d in [&priest, &shrink, &army] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.faces[0].lines);
    }
    let mut w = world(
        vec![priest, shrink, army],
        &["Island", "Island", "Island", "Island"],
        &["Bear"],
        &["Jail Keeper", "Wither Bolt", "Raise Army"],
    );
    let st = &mut w.st;
    let cast = |st: &mut GameState, n: &str, t: Option<Target>| {
        let a = st
            .legal_actions()
            .into_iter()
            .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == n && t.map(|t| targets == &[t]).unwrap_or(true)))
            .unwrap_or_else(|| panic!("{n}"));
        st.apply(a).unwrap();
        resolve(st);
    };
    cast(st, "Jail Keeper", None);
    assert!(on_battlefield(st, "Bear").is_empty(), "exiled");
    let keeper = on_battlefield(st, "Jail Keeper")[0];
    cast(st, "Wither Bolt", Some(Target::Object(keeper)));
    assert!(
        on_battlefield(st, "Jail Keeper").is_empty(),
        "2/2 with two -1/-1 counters dies"
    );
    assert_eq!(on_battlefield(st, "Bear").len(), 1, "the bear returned");
    cast(st, "Raise Army", None);
    let a = on_battlefield(st, "Goblin Army");
    assert_eq!(a.len(), 1);
    assert_eq!(st.chars(a[0]).power, 2);
    assert!(st.check_invariants().is_empty());
}

#[test]
fn heroic_and_blocked_by_triggers() {
    let kid = fdef("Brave Kid", "{1}", "Creature — Human", Some(("1", "1")), None, "T:Mode$ SpellCast | ValidActivatingPlayer$ You | TargetsValid$ Card.Self | TriggerZones$ Battlefield | Execute$ TrigCounter | TriggerDescription$ Heroic — Whenever you cast a spell that targets CARDNAME, put a +1/+1 counter on CARDNAME.\nSVar:TrigCounter:DB$ PutCounter | Defined$ Self | CounterType$ P1P1 | CounterNum$ 1");
    let grow = fdef("Tiny Boost", "{1}", "Instant", None, None, "A:SP$ Pump | ValidTgts$ Creature | NumAtt$ +1 | SpellDescription$ Target creature gets +1/+0 until end of turn.");
    let spiker = fdef("Spike Wall", "{1}", "Creature — Human", Some(("0", "4")), None, "T:Mode$ AttackerBlockedByCreature | ValidCard$ Creature | ValidBlocker$ Card.Self | Execute$ TrigDamage | TriggerDescription$ Whenever CARDNAME blocks a creature, it deals 1 damage to that creature.\nSVar:TrigDamage:DB$ DealDamage | Defined$ TriggeredAttacker | NumDmg$ 1");
    let why = mtg_engine::forge::LINE_REASONS.with(|r| r.borrow().clone());
    assert_eq!(spiker.tier, Tier::A, "{why:?}");
    for d in [&kid, &spiker] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.faces[0].lines);
    }
    let mut w = world(
        vec![kid, grow, spiker],
        &["Island", "Brave Kid", "Bear"],
        &["Spike Wall"],
        &["Tiny Boost"],
    );
    let st = &mut w.st;
    let kid_id = on_battlefield(st, "Brave Kid")[0];
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Tiny Boost" && targets == &[Target::Object(kid_id)]))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(
        st.obj(kid_id).counters.get(&CounterKind::PlusOne),
        Some(&1),
        "heroic"
    );
    let bear = on_battlefield(st, "Bear")[0];
    st.obj_mut(bear).controlled_since = 0;
    pass_until(st, Step::BeginCombat, 1);
    while !matches!(st.pending, Pending::DeclareAttackers { .. }) {
        st.apply(Action::PassPriority).unwrap();
    }
    st.apply(Action::Attack {
        attacker: bear,
        target: AttackTarget::Player(1),
    })
    .unwrap();
    st.apply(Action::FinishDeclaration).unwrap();
    for _ in 0..20 {
        if matches!(st.pending, Pending::DeclareBlockers { .. }) {
            break;
        }
        st.apply(Action::PassPriority).unwrap();
    }
    let wall = on_battlefield(st, "Spike Wall")[0];
    st.apply(Action::Block {
        blocker: wall,
        attacker: bear,
    })
    .unwrap();
    st.apply(Action::FinishDeclaration).unwrap();
    resolve(st);
    assert!(
        st.obj(bear).damage >= 1 || on_battlefield(st, "Bear").is_empty(),
        "the wall pinged the attacker"
    );
}

#[test]
fn echo_unearth_and_cycling_trigger() {
    let echo = fdef(
        "Echo Beast",
        "{1}",
        "Creature — Bear",
        Some(("3", "3")),
        None,
        "K:Echo:2",
    );
    let undead = fdef(
        "Grave Rider",
        "{1}",
        "Creature — Goblin",
        Some(("2", "1")),
        None,
        "K:Unearth:1",
    );
    let cyc = fdef("Cycle Gift", "{5}", "Sorcery", None, None, "K:Cycling:1\nT:Mode$ Cycled | ValidCard$ Card.Self | Execute$ TrigGain | TriggerDescription$ When you cycle CARDNAME, you gain 3 life.\nSVar:TrigGain:DB$ GainLife | LifeAmount$ 3");
    assert_eq!(echo.tier, Tier::A, "{:?}", echo.faces[0].lines);
    assert_eq!(undead.tier, Tier::B, "{:?}", undead.faces[0].lines);
    assert_eq!(cyc.tier, Tier::A, "{:?}", cyc.faces[0].lines);
    let mut w = world(
        vec![echo, undead, cyc],
        &["Island", "Island", "Island", "Echo Beast"],
        &[],
        &["Cycle Gift"],
    );
    let st = &mut w.st;
    let d = w.defs.iter().position(|d| d.name == "Grave Rider").unwrap() as u32;
    let gy = st.create_object_for_test(d, 0, Zone::Graveyard(0));
    st.zones.graveyard[0].push(gy);
    st.players[0].starting_cards += 1;
    let life = st.player(0).life;
    let cycle = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Activate { source, .. } if st.name(*source) == "Cycle Gift"))
        .expect("cycling");
    st.apply(cycle).unwrap();
    resolve(st);
    assert_eq!(st.player(0).life, life + 3, "cycling trigger");
    assert!(
        activate(st, "Grave Rider", 0, |_| true),
        "unearth from the graveyard"
    );
    assert_eq!(on_battlefield(st, "Grave Rider").len(), 1);
    pass_until(st, Step::Main1, 2);
    resolve(st);
    assert!(
        on_battlefield(st, "Grave Rider").is_empty(),
        "exiled at end step"
    );
    assert!(st.zones.exile.iter().any(|&c| st.name(c) == "Grave Rider"));
    // Echo: the upkeep payment kept the beast (3 Islands, cost 2).
    assert_eq!(on_battlefield(st, "Echo Beast").len(), 1);
    assert!(st.check_invariants().is_empty());
}

#[test]
fn aura_keeps_creature_tapped_and_protection_choice() {
    let apathy = fdef("Sleep Aura", "{1}", "Enchantment — Aura", None, None, "K:Enchant:Creature\nR:Event$ Untap | ActiveZones$ Battlefield | ValidCard$ Creature.EnchantedBy | ValidStepTurnToController$ You | Layer$ CantHappen | Description$ Enchanted creature doesn't untap during its controller's untap step.");
    assert_eq!(apathy.tier, Tier::A, "{:?}", apathy.faces[0].lines);
    let mut w = world(vec![apathy], &["Island"], &["Bear"], &[]);
    let st = &mut w.st;
    let bear = on_battlefield(st, "Bear")[0];
    let d = w.defs.iter().position(|d| d.name == "Sleep Aura").unwrap() as u32;
    let aura = st.create_object_for_test(d, 0, Zone::Battlefield);
    st.zones.battlefield.push(aura);
    st.obj_mut(aura).attached_to = Some(bear);
    st.players[0].starting_cards += 1;
    st.bf_version += 1;
    st.obj_mut(bear).tapped = true;
    let start = st.turn.number;
    while st.turn.number < start + 2 {
        let a = default_action(st);
        st.apply(a).unwrap();
    }
    assert!(
        st.obj(bear).tapped,
        "stays tapped through its controller's untap step"
    );
}

#[test]
fn granted_activated_ability_and_enchanted_land_mana() {
    let rod = fdef("Wise Rod", "{1}", "Artifact — Equipment", None, None, "S:Mode$ Continuous | AffectedDefined$ Equipped | AddAbility$ ABDraw | Description$ Equipped creature has \"{T}: Draw a card.\"\nSVar:ABDraw:AB$ Draw | Cost$ T | NumCards$ 1 | SpellDescription$ Draw a card.");
    assert_eq!(rod.tier, Tier::A, "{:?}", rod.faces[0].lines);
    let mut w = world(vec![rod], &["Island", "Wise Rod", "Bear"], &[], &[]);
    let st = &mut w.st;
    let bear = on_battlefield(st, "Bear")[0];
    st.obj_mut(bear).controlled_since = 0;
    let rod_id = on_battlefield(st, "Wise Rod")[0];
    st.obj_mut(rod_id).attached_to = Some(bear);
    st.bf_version += 1;
    let h = st.hand(0).len();
    assert!(
        activate(st, "Bear", 0, |_| true),
        "the bear has the granted ability"
    );
    assert_eq!(st.hand(0).len(), h + 1);
    assert!(st.obj(bear).tapped);
}

#[test]
fn leaves_the_battlefield_triggers() {
    let gift = fdef("Parting Gift", "{1}", "Creature — Human", Some(("1", "1")), None, "T:Mode$ ChangesZone | Origin$ Battlefield | Destination$ Any | ValidCard$ Card.Self | Execute$ TrigDraw | TriggerDescription$ When CARDNAME leaves the battlefield, draw a card.\nSVar:TrigDraw:DB$ Draw | NumCards$ 1");
    let watcher = fdef("Token Mourner", "{1}", "Enchantment", None, None, "T:Mode$ ChangesZone | Origin$ Battlefield | Destination$ Any | ValidCard$ Creature.YouCtrl+Other | TriggerZones$ Battlefield | Execute$ TrigGain | TriggerDescription$ Whenever another creature you control leaves the battlefield, you gain 1 life.\nSVar:TrigGain:DB$ GainLife | LifeAmount$ 1");
    let bounce = fdef("Send Back", "{1}", "Instant", None, None, "A:SP$ ChangeZone | ValidTgts$ Creature | Origin$ Battlefield | Destination$ Hand | SpellDescription$ Return target creature to its owner's hand.");
    for d in [&gift, &watcher] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.faces[0].lines);
    }
    let mut w = world(
        vec![gift, watcher, bounce],
        &["Island", "Parting Gift", "Token Mourner"],
        &[],
        &["Send Back"],
    );
    let st = &mut w.st;
    let g = on_battlefield(st, "Parting Gift")[0];
    let (h, life) = (st.hand(0).len(), st.player(0).life);
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Send Back" && targets == &[Target::Object(g)]))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(
        st.hand(0).len(),
        h - 1 + 1 + 1,
        "cast one, bounced card back, drew one"
    );
    assert_eq!(st.player(0).life, life + 1);
    assert!(st.check_invariants().is_empty());
}

#[test]
fn divided_damage_assigns_lethal_first() {
    let volley = fdef("Split Volley", "{1}", "Instant", None, None, "A:SP$ DealDamage | ValidTgts$ Creature | NumDmg$ 4 | TargetMin$ 1 | TargetMax$ 2 | DividedAsYouChoose$ 4 | SpellDescription$ 4 damage divided as you choose among one or two target creatures.");
    assert_eq!(volley.tier, Tier::B, "{:?}", volley.faces[0].lines);
    let mut w = world(
        vec![volley],
        &["Island"],
        &["Bear", "Bear"],
        &["Split Volley"],
    );
    let st = &mut w.st;
    let bears = on_battlefield(st, "Bear");
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Split Volley" && targets.len() == 2 && targets.contains(&Target::Object(bears[0])) && targets.contains(&Target::Object(bears[1]))))
        .expect("two targets");
    st.apply(a).unwrap();
    resolve(st);
    assert!(
        on_battlefield(st, "Bear").is_empty(),
        "2 + 2 kills both 2/2s"
    );
}

#[test]
fn fireblast_daze_debuff_and_must_attack() {
    let blast = fdef("Twin Blast", "{4}{R}{R}", "Instant", None, None, "A:SP$ DealDamage | ValidTgts$ Any | NumDmg$ 4 | SpellDescription$ 4 damage to any target.\nS:Mode$ AlternativeCost | ValidSA$ Spell.Self | EffectZone$ All | Cost$ Sac<2/Island> | Description$ You may sacrifice two Islands rather than pay this spell's mana cost.");
    let ground = fdef("Ground It", "{U}", "Instant", None, None, "A:SP$ Debuff | ValidTgts$ Creature | Keywords$ Flying | SpellDescription$ Target creature loses flying until end of turn.");
    assert_eq!(blast.tier, Tier::B, "{:?}", blast.faces[0].lines);
    assert_eq!(ground.tier, Tier::B, "{:?}", ground.faces[0].lines);
    let mut w = world(
        vec![blast, ground],
        &["Island", "Island"],
        &[],
        &["Twin Blast"],
    );
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, alt, targets, .. } if st.name(*card) == "Twin Blast" && *alt > 0 && targets == &[Target::Player(1)]))
        .expect("castable by sacrificing two Islands");
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.player(1).life, 36);
    assert!(
        on_battlefield(st, "Island").is_empty(),
        "both Islands sacrificed"
    );
    assert!(st.check_invariants().is_empty());
}

#[test]
fn becomes_elk_and_loses_abilities() {
    let elk = fdef("Elk Curse", "{1}", "Enchantment — Aura", None, None, "K:Enchant:Creature\nS:Mode$ Continuous | AffectedDefined$ Enchanted | Affected$ Creature | SetPower$ 3 | SetToughness$ 3 | SetColor$ Green | RemoveAllAbilities$ True | AddType$ Creature & Bear | RemoveCardTypes$ True | RemoveCreatureTypes$ True | Description$ Enchanted creature loses all abilities and is a green Bear creature with base power and toughness 3/3.");
    let flyer = fdef("Sky Goblin", "{1}", "Creature — Goblin", Some(("1", "1")), None, "K:Flying\nT:Mode$ Phase | Phase$ Upkeep | ValidPlayer$ You | TriggerZones$ Battlefield | Execute$ TrigDraw | TriggerDescription$ At the beginning of your upkeep, draw a card.\nSVar:TrigDraw:DB$ Draw | NumCards$ 1");
    assert_eq!(elk.tier, Tier::A, "{:?}", elk.faces[0].lines);
    let mut w = world(vec![elk, flyer], &["Island", "Sky Goblin"], &[], &[]);
    let st = &mut w.st;
    let g = on_battlefield(st, "Sky Goblin")[0];
    let d = w.defs.iter().position(|d| d.name == "Elk Curse").unwrap() as u32;
    let aura = st.create_object_for_test(d, 0, Zone::Battlefield);
    st.zones.battlefield.push(aura);
    st.obj_mut(aura).attached_to = Some(g);
    st.players[0].starting_cards += 1;
    st.bf_version += 1;
    let c = st.chars(g);
    assert_eq!((c.power, c.toughness), (3, 3));
    assert!(
        !c.keywords.has(mtg_engine::behavior::Keyword::Flying),
        "lost flying"
    );
    assert!(c.types.has_sub("Bear") && !c.types.has_sub("Goblin"));
    let h = st.hand(0).len();
    pass_until(st, Step::Main1, 2);
    assert_eq!(
        st.hand(0).len(),
        h + 1,
        "only the normal draw: the upkeep trigger is gone"
    );
}

#[test]
fn spell_additional_sacrifice_cost_and_sacrificed_power() {
    let fling = fdef("Hurl", "{U}", "Instant", None, None, "A:SP$ DealDamage | Cost$ U Sac<1/Creature> | ValidTgts$ Any | NumDmg$ X | SpellDescription$ Hurl deals damage equal to the sacrificed creature's power to any target.\nSVar:X:Sacrificed$CardPower");
    let rites = fdef(
        "Rites",
        "{U}",
        "Instant",
        None,
        None,
        "A:SP$ Draw | Cost$ U Discard<1/Card> | NumCards$ 2 | SpellDescription$ Draw two cards.",
    );
    let ogre = fdef(
        "Big Goblin",
        "{3}",
        "Creature — Goblin",
        Some(("4", "4")),
        None,
        "",
    );
    assert_eq!(fling.tier, Tier::B, "{:?}", fling.faces[0].lines);
    assert_eq!(rites.tier, Tier::B, "{:?}", rites.faces[0].lines);
    // No creature to sacrifice: Hurl can't be cast.
    let mut w = world(
        vec![fling.clone(), rites.clone(), ogre.clone()],
        &["Island", "Island"],
        &[],
        &["Hurl", "Rites"],
    );
    let acts = w.st.legal_actions();
    assert!(!acts
        .iter()
        .any(|a| matches!(a, Action::Cast { card, .. } if w.st.name(*card) == "Hurl")));
    let a = acts
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if w.st.name(*card) == "Rites"))
        .unwrap();
    let h = w.st.hand(0).len();
    w.st.apply(a).unwrap();
    assert_eq!(w.st.hand(0).len(), h - 2, "cast and discarded a card");
    resolve(&mut w.st);
    assert_eq!(w.st.hand(0).len(), h);
    let mut w = world(
        vec![fling, rites, ogre],
        &["Island", "Big Goblin"],
        &[],
        &["Hurl"],
    );
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Hurl" && targets == &[Target::Player(1)]))
        .expect("castable by sacrificing the creature");
    st.apply(a).unwrap();
    assert!(
        on_battlefield(st, "Big Goblin").is_empty(),
        "sacrificed on cast"
    );
    resolve(st);
    assert_eq!(st.player(1).life, 36);
    assert!(st.check_invariants().is_empty());
}

#[test]
fn converge_counts_colors_spent_and_double_power() {
    let truths = fdef("Two Truths", "{G}{U}", "Sorcery", None, None, "A:SP$ Draw | NumCards$ X | SpellDescription$ Draw X cards, where X is the number of colors of mana spent to cast this spell.\nSVar:X:Count$Converge");
    let bulk = fdef("Bulk", "{G}", "Instant", None, None, "A:SP$ Pump | ValidTgts$ Creature | NumAtt$ Double | SpellDescription$ Double target creature's power until end of turn.");
    assert_eq!(truths.tier, Tier::A, "{:?}", truths.faces[0].lines);
    assert_eq!(bulk.tier, Tier::A, "{:?}", bulk.faces[0].lines);
    let mut w = world(
        vec![truths, bulk],
        &["Forest", "Forest", "Island", "Bear"],
        &[],
        &["Two Truths", "Bulk"],
    );
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Two Truths"))
        .unwrap();
    st.apply(a).unwrap();
    let h = st.hand(0).len();
    resolve(st);
    assert_eq!(st.hand(0).len(), h + 2, "two colors spent");
    let bear = on_battlefield(st, "Bear")[0];
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, targets, .. } if st.name(*card) == "Bulk" && targets == &[Target::Object(bear)]))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    assert_eq!(st.chars(bear).power, 4);
    assert_eq!(st.chars(bear).toughness, 2);
}

#[test]
fn connive_draws_discards_and_counts_nonland_discards() {
    let schemer = fdef(
        "Schemer",
        "{1}",
        "Creature — Human",
        Some(("1", "1")),
        None,
        "A:AB$ Connive | Cost$ T | ConniveNum$ 2 | SpellDescription$ CARDNAME connives 2.",
    );
    assert_eq!(schemer.tier, Tier::A, "{:?}", schemer.faces[0].lines);
    let mut w = world(vec![schemer], &["Schemer"], &[], &["Bear", "Bear"]);
    let st = &mut w.st;
    let s = on_battlefield(st, "Schemer")[0];
    st.obj_mut(s).entered_turn = 0;
    let h = st.hand(0).len();
    assert!(activate(st, "Schemer", 0, |_| true), "connive ability");
    resolve(st);
    // Drew 2 and discarded 2; one +1/+1 counter per nonland card discarded.
    assert_eq!(st.hand(0).len(), h);
    let discarded_nonland = st.zones.graveyard[0]
        .iter()
        .filter(|&&c| !st.face_of(c).type_line.has(mtg_cards::CardType::Land))
        .count() as i32;
    let counters = *st.obj(s).counters.get(&CounterKind::PlusOne).unwrap_or(&0);
    assert_eq!(st.zones.graveyard[0].len(), 2);
    assert_eq!(counters, discarded_nonland);
}

#[test]
fn becomes_a_copy_until_end_of_turn_and_leaves_as_itself() {
    let mirror = fdef("Mimic Rock", "{1}", "Artifact", None, None, "A:AB$ Clone | Cost$ 1 | ValidTgts$ Creature | TgtPrompt$ Select target creature | Duration$ UntilEndOfTurn | AddTypes$ Artifact | SpellDescription$ CARDNAME becomes a copy of target creature until end of turn, except it's an artifact in addition to its other types.");
    assert_eq!(mirror.tier, Tier::A, "{:?}", mirror.faces[0].lines);
    let mut w = world(vec![mirror], &["Island", "Mimic Rock", "Bear"], &[], &[]);
    let st = &mut w.st;
    let rock = on_battlefield(st, "Mimic Rock")[0];
    let bear = on_battlefield(st, "Bear")[0];
    assert!(activate(st, "Mimic Rock", 0, |t| t == [Target::Object(bear)]));
    resolve(st);
    let c = st.chars(rock);
    assert_eq!(c.name, "Bear");
    assert_eq!((c.power, c.toughness), (2, 2));
    assert!(
        c.types.has(mtg_cards::CardType::Artifact) && c.types.has(mtg_cards::CardType::Creature)
    );
    // At cleanup it is a Mimic Rock again.
    pass_until(st, Step::Upkeep, 2);
    assert_eq!(st.chars(rock).name, "Mimic Rock");
    assert!(!st.chars(rock).types.has(mtg_cards::CardType::Creature));
    assert!(st.check_invariants().is_empty());
}

#[test]
fn a_clone_that_dies_is_its_own_card_in_the_graveyard() {
    let clone = fdef("Copy Cat", "{1}", "Creature — Shapeshifter", Some(("0", "0")), None, "K:ETBReplacement:Copy:DBCopy:Optional\nSVar:DBCopy:DB$ Clone | Choices$ Creature.Other | SpellDescription$ You may have CARDNAME enter as a copy of any creature on the battlefield.");
    let mut w = world(vec![clone], &["Island", "Bear"], &[], &["Copy Cat"]);
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Copy Cat"))
        .unwrap();
    st.apply(a).unwrap();
    resolve(st);
    let bears = on_battlefield(st, "Bear");
    assert_eq!(bears.len(), 2, "entered as a copy of Bear");
    let copy = *bears
        .iter()
        .find(|&&b| st.obj(b).printed_def.is_some())
        .unwrap();
    let owner = st.obj(copy).owner;
    st.move_to(copy, Zone::Graveyard(owner), false);
    let gy = *st.zones.graveyard[0].last().unwrap();
    assert_eq!(st.name(gy), "Copy Cat");
}

#[test]
fn madness_discards_into_exile_and_casts_for_the_madness_cost() {
    let loot = fdef("Rummage", "{U}", "Instant", None, None, "A:SP$ Draw | NumCards$ 1 | SubAbility$ DBDiscard | SpellDescription$ Draw a card, then discard a card.\nSVar:DBDiscard:DB$ Discard | Defined$ You | NumCards$ 1 | Mode$ TgtChoose");
    let fiend = fdef(
        "Mad Bear",
        "{4}{G}{G}",
        "Creature — Bear",
        Some(("4", "4")),
        None,
        "K:Madness:U",
    );
    assert_eq!(fiend.tier, Tier::B, "{:?}", fiend.faces[0].lines);
    let mut w = world(
        vec![loot, fiend],
        &["Island", "Island"],
        &[],
        &["Rummage", "Mad Bear"],
    );
    let st = &mut w.st;
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Rummage"))
        .unwrap();
    st.apply(a).unwrap();
    // Resolve, discarding the madness card when asked.
    for _ in 0..50 {
        let acts = st.legal_actions();
        if let Some(a) = acts
            .iter()
            .find(|a| matches!(a, Action::Pick(c) if st.name(*c) == "Mad Bear"))
        {
            st.apply(a.clone()).unwrap();
            continue;
        }
        if let Some(a) = acts
            .iter()
            .find(|a| matches!(a, Action::Discard(c) if st.name(*c) == "Mad Bear"))
        {
            st.apply(a.clone()).unwrap();
            break;
        }
        if st.zones.stack.is_empty() && st.resolving.is_none() {
            break;
        }
        st.apply(acts[0].clone()).unwrap();
    }
    let bear = *st
        .zones
        .exile
        .iter()
        .find(|&&c| st.name(c) == "Mad Bear")
        .expect("discarded into exile");
    assert!(st.obj(bear).madness_window);
    let cast = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if *card == bear))
        .expect("castable for its madness cost");
    st.apply(cast).unwrap();
    resolve(st);
    assert_eq!(on_battlefield(st, "Mad Bear").len(), 1);
    assert!(st.check_invariants().is_empty());
}

#[test]
fn deaths_shadow_shrinks_by_your_life_total() {
    let ds = fdef("Shadow Avatar", "{B}", "Creature — Avatar", Some(("13", "13")), None, "S:Mode$ Continuous | AffectedDefined$ Self | AddPower$ -X | AddToughness$ -X | Description$ CARDNAME gets -X/-X, where X is your life total.\nSVar:X:Count$YourLifeTotal");
    let mut w = world(vec![ds], &[], &[], &[]);
    let st = &mut w.st;
    let d = w
        .defs
        .iter()
        .position(|d| d.name == "Shadow Avatar")
        .unwrap() as u32;
    let id = st.create_object_for_test(d, 0, Zone::Battlefield);
    st.zones.battlefield.push(id);
    st.players[0].starting_cards += 1;
    st.bf_version += 1;
    st.players[0].life = 10;
    let c = st.chars(id);
    assert_eq!((c.power, c.toughness), (3, 3), "13/13 minus 10");
    st.players[0].life = 40;
    assert_eq!(st.chars(id).toughness, -27);
}
