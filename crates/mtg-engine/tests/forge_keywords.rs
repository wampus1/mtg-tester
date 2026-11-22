//! Scenario tests for keyword, static-ability and replacement-effect mechanics translated from
//! Forge. Each card is a synthetic card plus a synthetic Forge script, translated by the real
//! translator.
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

/// A transforming double-faced card: front `name` (cost, types, P/T), back `back` (types, P/T).
fn dfc(
    name: &str,
    cost: &str,
    types: &str,
    pt: (&str, &str),
    back: &str,
    back_types: &str,
    back_pt: (&str, &str),
    script: &str,
    back_script: &str,
) -> CardDef {
    install_subtypes();
    let mut c = card(name, cost, types, "(see script)", Some(pt));
    let b = card(back, "", back_types, "(see script)", Some(back_pt));
    let mut bf = b.faces[0].clone();
    bf.mana_cost = mtg_cards::ManaCost::none();
    c.faces.push(bf);
    c.layout = mtg_cards::Layout::Transform;
    c.name = format!("{name} // {back}");
    let text = format!("Name:{name}\n{script}\nALTERNATE\nName:{back}\n{back_script}");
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

fn cast(st: &mut GameState, name: &str, pick: impl Fn(&Action) -> bool) -> bool {
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == name) && pick(a));
    match a {
        Some(a) => {
            st.apply(a).unwrap();
            resolve(st);
            true
        }
        None => false,
    }
}

fn add_mana(st: &mut GameState, p: u8, t: mtg_engine::mana::ManaType, n: usize) {
    for _ in 0..n {
        st.players[p as usize].pool.add(t, false);
    }
}

#[test]
fn etb_counters_computed_amount() {
    let elite = fdef(
        "Test Elite",
        "{3}{G}",
        "Creature — Bear",
        Some(("0", "0")),
        None,
        "K:etbCounter:P1P1:X:no Condition:enters with X +1/+1 counters, X = lands you control.\nSVar:X:Count$Valid Land.YouCtrl",
    );
    assert_eq!(elite.tier, Tier::A, "{:?}", elite.front().lines);
    let mut w = world(
        vec![elite],
        &["Forest", "Forest", "Island"],
        &[],
        &["Test Elite"],
    );
    let st = &mut w.st;
    add_mana(st, 0, mtg_engine::mana::ManaType::G, 4);
    assert!(cast(st, "Test Elite", |_| true));
    let e = on_battlefield(st, "Test Elite")[0];
    assert_eq!(st.chars(e).power, 3, "three lands: three counters");
}

#[test]
fn raise_cost_taxes_matching_spells() {
    let thalia = fdef(
        "Test Thalia",
        "{1}{W}",
        "Creature — Human",
        Some(("2", "1")),
        None,
        "S:Mode$ RaiseCost | ValidCard$ Card.nonCreature | Type$ Spell | Amount$ 1 | Description$ Noncreature spells cost {1} more to cast.",
    );
    let leech = fdef(
        "Test Leech",
        "{1}{G}",
        "Creature — Bear",
        Some(("2", "2")),
        None,
        "S:Mode$ RaiseCost | ValidCard$ Card.Green | Activator$ You | Type$ Spell | Cost$ G | Description$ Green spells you cast cost {G} more to cast.",
    );
    let hurkyl = fdef(
        "Test Hurkyl",
        "{1}{U}",
        "Instant",
        None,
        None,
        "S:Mode$ RaiseCost | Affected$ Card.Self | Type$ Spell | Condition$ NotPlayerTurn | EffectZone$ All | Amount$ 3 | Description$ costs 3 more if not your turn.\nA:SP$ Draw | NumCards$ 1 | SpellDescription$ Draw.",
    );
    for d in [&thalia, &leech, &hurkyl] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    let mut w = world(
        vec![thalia, leech, hurkyl],
        &[],
        &["Test Thalia", "Test Leech"],
        &["Rock", "Bear", "Test Hurkyl"],
    );
    let st = &mut w.st;
    let rock = in_hand(st, 0, "Rock").unwrap();
    let bear = in_hand(st, 0, "Bear").unwrap();
    let hk = in_hand(st, 0, "Test Hurkyl").unwrap();
    assert_eq!(
        st.spell_cost(0, rock, 0, 0).mana_value(),
        3,
        "Thalia taxes artifacts"
    );
    assert_eq!(
        st.spell_cost(0, bear, 0, 0).mana_value(),
        2,
        "creature spells untaxed; the Leech taxes only its controller"
    );
    assert_eq!(
        st.spell_cost(0, hk, 0, 0).mana_value(),
        3,
        "own turn: +1 from Thalia only"
    );
    let leech = on_battlefield(st, "Test Leech")[0];
    st.obj_mut(leech).controller = 0;
    st.bf_version += 1;
    assert_eq!(st.spell_cost(0, bear, 0, 0).to_string(), "{1}{G}{G}");
}

#[test]
fn exile_instead_of_dying() {
    let coil = fdef("Test Coil", "{1}{R}", "Sorcery", None, None, "A:SP$ DealDamage | ValidTgts$ Creature | NumDmg$ 4 | ReplaceDyingDefined$ Targeted | SpellDescription$ 4 damage; exile if it would die.");
    let anger = fdef("Test Anger", "{1}{R}{R}", "Sorcery", None, None, "A:SP$ DamageAll | ValidCards$ Creature | NumDmg$ 3 | RememberDamaged$ True | ReplaceDyingDefined$ Remembered | SubAbility$ DBCleanup | SpellDescription$ 3 to each creature.\nSVar:DBCleanup:DB$ Cleanup | ClearRemembered$ True");
    for d in [&coil, &anger] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    let mut w = world(
        vec![coil, anger],
        &["Bear"],
        &["Bear", "Bear"],
        &["Test Coil", "Test Anger"],
    );
    let st = &mut w.st;
    add_mana(st, 0, mtg_engine::mana::ManaType::R, 2);
    let theirs: Vec<ObjectId> = st.battlefield_of(1).collect();
    assert!(cast(
        st,
        "Test Coil",
        |a| matches!(a, Action::Cast { targets, .. } if targets == &vec![Target::Object(theirs[0])])
    ));
    assert_eq!(
        st.zones.graveyard[1].len(),
        0,
        "exiled, not put into the graveyard"
    );
    // Later the same turn it is still exiled instead (the replacement lasts for the turn).
    add_mana(st, 0, mtg_engine::mana::ManaType::R, 3);
    assert!(cast(st, "Test Anger", |_| true));
    assert!(on_battlefield(st, "Bear").is_empty());
    assert_eq!(
        st.zones.graveyard[0].len(),
        2,
        "only the two sorceries are in A's graveyard (A's bear was exiled)"
    );
    assert_eq!(st.zones.graveyard[1].len(), 0);
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

#[test]
fn morph_face_down_and_turn_face_up() {
    let m = fdef(
        "Test Morph",
        "{4}{G}{G}",
        "Creature — Bear",
        Some(("5", "5")),
        None,
        "K:Trample\nK:Megamorph:1 G\nT:Mode$ TurnFaceUp | ValidCard$ Card.Self | Execute$ TrigDraw | TriggerZones$ Battlefield | TriggerDescription$ When turned face up, draw a card.\nSVar:TrigDraw:DB$ Draw | NumCards$ 1",
    );
    assert_eq!(m.tier, Tier::A, "{:?} {:?}", m.front().lines, m.notes);
    let mut w = world(vec![m], &[], &[], &["Test Morph"]);
    let st = &mut w.st;
    add_mana(st, 0, mtg_engine::mana::ManaType::G, 3);
    let card = in_hand(st, 0, "Test Morph").unwrap();
    assert!(
        !st.legal_actions()
            .iter()
            .any(|a| matches!(a, Action::Cast { card: c, alt: 0, .. } if *c == card)),
        "the normal cost is not payable with three mana"
    );
    assert!(cast(st, "Test Morph", |a| matches!(
        a,
        Action::Cast { alt: 1, .. }
    )));
    let id = st
        .zones
        .battlefield
        .iter()
        .copied()
        .find(|&i| st.is_face_down(i))
        .expect("face-down permanent");
    let c = st.chars(id);
    assert_eq!((c.power, c.toughness), (2, 2));
    assert!(c.name.is_empty() && c.colors.0 == 0);
    assert!(!c.keywords.has(mtg_engine::behavior::Keyword::Trample));
    // Turn it face up for {1}{G}: no stack, it gets a +1/+1 counter, its trigger draws.
    add_mana(st, 0, mtg_engine::mana::ManaType::G, 2);
    let h = st.hand(0).len();
    let up = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Activate { source, .. } if *source == id))
        .expect("turn face up");
    st.apply(up).unwrap();
    assert!(!st.is_face_down(id), "turned face up immediately");
    resolve(st);
    let c = st.chars(id);
    assert_eq!((c.power, c.toughness), (6, 6), "megamorph counter");
    assert!(c.keywords.has(mtg_engine::behavior::Keyword::Trample));
    assert_eq!(st.hand(0).len(), h + 1, "turned-face-up trigger");
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

#[test]
fn transform_keeps_the_object_and_flips_characteristics() {
    let d = dfc(
        "Test Pup",
        "{1}{G}",
        "Creature — Human",
        ("1", "1"),
        "Test Wolf",
        "Creature — Bear",
        ("3", "3"),
        "A:AB$ SetState | Cost$ 1 | Defined$ Self | Mode$ Transform | SpellDescription$ Transform CARDNAME.",
        "K:Flying\nT:Mode$ Transformed | ValidCard$ Card.Self | Execute$ TrigDraw | TriggerDescription$ When this transforms into CARDNAME, draw a card.\nSVar:TrigDraw:DB$ Draw | NumCards$ 1\nA:AB$ SetState | Cost$ 2 | Defined$ Self | Mode$ Transform | SpellDescription$ Transform CARDNAME.",
    );
    assert_eq!(d.tier, Tier::A, "{:?} {:?}", d.faces[1].lines, d.notes);
    let mut w = world(
        vec![d],
        &["Test Pup // Test Wolf", "Forest", "Forest", "Forest"],
        &[],
        &[],
    );
    let st = &mut w.st;
    let id = on_battlefield(st, "Test Pup // Test Wolf")[0];
    st.obj_mut(id).counters.insert(CounterKind::PlusOne, 1);
    let h = st.hand(0).len();
    assert!(activate(st, "Test Pup // Test Wolf", 0, |_| true));
    assert!(st.try_obj(id).is_some(), "same object");
    let c = st.chars(id);
    assert_eq!((c.power, c.toughness), (4, 4), "back face plus its counter");
    assert!(c.keywords.has(mtg_engine::behavior::Keyword::Flying));
    assert_eq!(st.hand(0).len(), h + 1, "transformed trigger");
    assert!(activate(st, "Test Pup // Test Wolf", 0, |_| true));
    assert_eq!(st.chars(id).power, 2, "transformed back");
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

#[test]
fn protection_from_a_card_type() {
    let ward = fdef(
        "Test Warden",
        "{1}{W}",
        "Creature — Human",
        Some(("2", "2")),
        None,
        "K:Protection:Artifact:artifacts",
    );
    let zap = fdef("Test Zap", "{1}", "Artifact", None, None, "A:AB$ DealDamage | Cost$ T | ValidTgts$ Creature | NumDmg$ 1 | SpellDescription$ 1 damage.");
    assert_eq!(ward.tier, Tier::A, "{:?}", ward.front().lines);
    let mut w = world(
        vec![ward, zap],
        &["Test Zap", "Bear"],
        &["Test Warden"],
        &[],
    );
    let st = &mut w.st;
    let warden = on_battlefield(st, "Test Warden")[0];
    let bear = on_battlefield(st, "Bear")[0];
    assert!(
        !activate(st, "Test Zap", 0, |t| t == [Target::Object(warden)]),
        "can't be targeted by an artifact's ability"
    );
    st.deal_damage(
        on_battlefield(st, "Test Zap")[0],
        DamageTarget::Object(warden),
        3,
        false,
    );
    assert_eq!(
        st.obj(warden).damage,
        0,
        "damage from artifacts is prevented"
    );
    assert!(activate(st, "Test Zap", 0, |t| t == [Target::Object(bear)]));
}

#[test]
fn graveyard_replacements() {
    let rip = fdef("Test Peace", "{1}{W}", "Enchantment", None, None, "R:Event$ Moved | ActiveZones$ Battlefield | Destination$ Graveyard | ValidCard$ Card.OppOwn | ReplaceWith$ Exile | Description$ Opponents' cards are exiled instead.\nSVar:Exile:DB$ ChangeZone | Hidden$ True | Origin$ All | Destination$ Exile | Defined$ ReplacedCard");
    let colossus = fdef("Test Colossus", "{12}", "Artifact Creature — Golem", Some(("11", "11")), None, "R:Event$ Moved | Destination$ Graveyard | ValidCard$ Card.Self | ReplaceWith$ DBShuffle | Description$ Shuffle it into its owner's library instead.\nSVar:DBShuffle:DB$ ChangeZone | Hidden$ True | Origin$ All | Destination$ Library | Defined$ ReplacedCard | Reveal$ True | Shuffle$ True");
    for d in [&rip, &colossus] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    let mut w = world(
        vec![rip, colossus],
        &["Test Peace", "Bear", "Test Colossus"],
        &["Bear"],
        &[],
    );
    let st = &mut w.st;
    let lib = st.zones.library[0].len();
    for id in st.zones.battlefield.clone() {
        if st.is_creature(id) {
            let owner = st.obj(id).owner;
            st.move_to(id, Zone::Graveyard(owner), false);
        }
    }
    assert_eq!(
        st.zones.graveyard[0].len(),
        1,
        "A's bear: A is not an opponent"
    );
    assert_eq!(
        st.zones.graveyard[1].len(),
        0,
        "the opponent's bear is exiled"
    );
    assert_eq!(st.zones.exile.len(), 1);
    assert_eq!(st.zones.library[0].len(), lib + 1, "colossus shuffled in");
}

#[test]
fn fog_effect_and_partial_prevention() {
    let fog = fdef("Test Fog", "{G}", "Instant", None, None, "A:SP$ Effect | ReplacementEffects$ RPrevent | SpellDescription$ Prevent all combat damage that would be dealt to players this turn.\nSVar:RPrevent:Event$ DamageDone | Prevent$ True | IsCombat$ True | ActiveZones$ Command | ValidTarget$ Player | Description$ Prevent combat damage to players.");
    let seraph = fdef("Test Seraph", "{3}{W}", "Creature — Human", Some(("3", "4")), None, "R:Event$ DamageDone | ActiveZones$ Battlefield | ValidSource$ Card.OppCtrl,Emblem.OppCtrl | ValidTarget$ You | ReplaceWith$ DBReplace | PreventionEffect$ True | Description$ Prevent 1 of damage an opponent's source would deal to you.\nSVar:DBReplace:DB$ ReplaceDamage | Amount$ 1");
    for d in [&fog, &seraph] {
        assert_eq!(d.tier, Tier::A, "{}: {:?}", d.name, d.front().lines);
    }
    let mut w = world(
        vec![fog, seraph],
        &["Bear"],
        &["Test Seraph"],
        &["Test Fog"],
    );
    let st = &mut w.st;
    let bear = on_battlefield(st, "Bear")[0];
    st.deal_damage(bear, DamageTarget::Player(1), 2, false);
    assert_eq!(st.player(1).life, 39, "one of the two damage prevented");
    add_mana(st, 0, mtg_engine::mana::ManaType::G, 1);
    assert!(cast(st, "Test Fog", |_| true));
    st.deal_damage(bear, DamageTarget::Player(1), 5, true);
    assert_eq!(st.player(1).life, 39, "combat damage to players prevented");
    st.deal_damage(bear, DamageTarget::Player(1), 3, false);
    assert_eq!(
        st.player(1).life,
        37,
        "noncombat damage still dealt (minus one)"
    );
}

#[test]
fn cumulative_upkeep_sacrifices_when_unpaid() {
    let d = fdef(
        "Test Mammoth",
        "{1}{G}",
        "Creature — Bear",
        Some(("5", "5")),
        None,
        "K:Cumulative upkeep:1",
    );
    assert_eq!(d.tier, Tier::A, "{:?}", d.front().lines);
    let mut w = world(vec![d], &["Test Mammoth", "Forest"], &[], &[]);
    let st = &mut w.st;
    pass_until(st, Step::Main1, 2);
    let id = on_battlefield(st, "Test Mammoth");
    assert_eq!(
        id.len(),
        1,
        "first upkeep: one age counter, paid with the Forest"
    );
    let age = st
        .obj(id[0])
        .counters
        .get(&CounterKind::named("AGE"))
        .copied();
    assert_eq!(age, Some(1));
    pass_until(st, Step::Main1, 3);
    assert!(
        on_battlefield(st, "Test Mammoth").is_empty(),
        "two age counters: {{2}} can't be paid with one Forest"
    );
}
