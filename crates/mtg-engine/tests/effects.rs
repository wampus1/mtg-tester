//! Scenario tests for DSL effects compiled from oracle-text templates.
use mtg_engine::behavior::Tier;
use mtg_engine::testkit::*;
use mtg_engine::*;

fn defs() -> Defs {
    Defs::new(vec![
        basic("Forest"),
        basic("Mountain"),
        basic("Island"),
        card("Shock Bolt", "{R}", "Instant", "Shock Bolt deals 3 damage to any target.", None),
        card("Grow Wide", "{2}{G}", "Sorcery", "Search your library for up to two basic land cards, reveal those cards, put one onto the battlefield tapped and the other into your hand, then shuffle.", None),
        card("Elf Scout", "{1}{G}", "Creature — Elf Scout", "When this creature enters, draw a card.", Some(("1", "1"))),
        card("Pirate Haul", "{1}{R}", "Sorcery", "Create two Treasure tokens.", None),
        card("Foundry", "{1}", "Artifact Creature — Dwarf", "Artifact spells you cast cost {1} less to cast.", Some(("1", "1"))),
        card("Widget", "{3}", "Artifact", "", None),
        card("Artificer Lord", "{2}{U}{U}", "Legendary Creature — Human Artificer", "Tap an untapped artifact you control: Add {U}.", Some(("1", "4"))),
        card("Thopter Maker", "{2}{U}", "Creature — Human Artificer", "Whenever you cast an artifact spell, create a 1/1 colorless Thopter artifact creature token with flying.", Some(("1", "4"))),
        card("Monk", "{1}{R}", "Creature — Human Monk", "Prowess", Some(("1", "2"))),
        card("Golem Count", "{4}", "Artifact Creature — Golem", "This creature's power and toughness are each equal to the number of artifacts you control.", Some(("*", "*"))),
        card("Choice Charm", "{G}", "Instant", "Choose one —\n• You gain 4 life.\n• Draw a card.", None),
        card("Peek", "{U}", "Sorcery", "Scry 2. Draw a card.", None),
        card("Cycler", "{5}", "Creature — Beast", "Cycling {2}", Some(("5", "5"))),
        card("No Way", "{U}{U}", "Instant", "Counter target spell.", None),
        card("Anthem Beast", "{G}", "Creature — Beast", "When this creature enters, you may draw a card.", Some(("1", "1"))),
    ])
}

fn setup(d: &Defs, mine: &[&str], hand: &[&str]) -> GameState {
    let setups = vec![
        PlayerSetup {
            name: "A".into(),
            kind: PlayerKind::Active,
            commanders: vec![],
            library: d.many("Forest", 60),
        },
        PlayerSetup {
            name: "D".into(),
            kind: PlayerKind::Dummy,
            commanders: vec![],
            library: vec![],
        },
    ];
    let mut st = GameState::new(
        GameConfig {
            seed: 3,
            ..Default::default()
        },
        d.defs.clone(),
        setups,
    );
    st.apply(Action::Keep).unwrap();
    for n in mine {
        let id = st.create_object_for_test(d.idx(n), 0, Zone::Battlefield);
        st.zones.battlefield.push(id);
    }
    for n in hand {
        let id = st.create_object_for_test(d.idx(n), 0, Zone::Hand(0));
        st.zones.hand[0].push(id);
        st.players[0].starting_cards += 1;
    }
    st.players[0].starting_cards += mine.len() as u32;
    pass_until(&mut st, Step::Main1, 2);
    st
}

fn cast(st: &mut GameState, name: &str, pick: impl Fn(&Action) -> bool) {
    let acts = st.legal_actions();
    let a = acts
        .iter()
        .find(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == name) && pick(a))
        .cloned()
        .unwrap_or_else(|| panic!("cannot cast {name}: {acts:?}"));
    st.apply(a).unwrap();
}

fn resolve_all(st: &mut GameState) {
    for _ in 0..50 {
        match &st.pending {
            Pending::Priority { .. } if !st.zones.stack.is_empty() => {
                st.apply(Action::PassPriority).unwrap()
            }
            Pending::Choose { .. } | Pending::YesNo { .. } | Pending::ChooseTargets { .. } => {
                let a = st
                    .legal_actions()
                    .into_iter()
                    .find(|a| !matches!(a, Action::FinishDeclaration))
                    .unwrap_or(Action::FinishDeclaration);
                st.apply(a).unwrap();
            }
            _ => return,
        }
    }
}

#[test]
fn compiled_tiers() {
    let d = defs();
    for n in [
        "Shock Bolt",
        "Grow Wide",
        "Elf Scout",
        "Pirate Haul",
        "Foundry",
        "Artificer Lord",
        "Thopter Maker",
        "Monk",
        "Golem Count",
        "Choice Charm",
        "Peek",
        "Cycler",
        "No Way",
    ] {
        let def = &d.defs[d.idx(n) as usize];
        assert_eq!(
            def.tier,
            Tier::A,
            "{n}: {:?} {:?}",
            def.notes,
            def.faces[0].lines
        );
    }
    assert_eq!(
        d.defs[d.idx("Anthem Beast") as usize].tier,
        Tier::B,
        "'you may' is approximated as always yes"
    );
}

/// Damage to any target: player and creature (rule 120).
#[test]
fn burn_spell() {
    let d = defs();
    let mut st = setup(
        &d,
        &["Mountain", "Elf Scout"],
        &["Shock Bolt", "Shock Bolt"],
    );
    cast(
        &mut st,
        "Shock Bolt",
        |a| matches!(a, Action::Cast { targets, .. } if targets == &vec![Target::Player(1)]),
    );
    resolve_all(&mut st);
    assert_eq!(st.player(1).life, 37);
    let elf = on_battlefield(&st, "Elf Scout")[0];
    st.obj_mut(elf).tapped = false;
    let m = on_battlefield(&st, "Mountain")[0];
    st.obj_mut(m).tapped = false;
    cast(
        &mut st,
        "Shock Bolt",
        |a| matches!(a, Action::Cast { targets, .. } if targets == &vec![Target::Object(elf)]),
    );
    resolve_all(&mut st);
    assert!(on_battlefield(&st, "Elf Scout").is_empty());
}

/// Land search: one to battlefield tapped, one to hand; library shuffled.
#[test]
fn ramp_spell() {
    let d = defs();
    let mut st = setup(&d, &["Forest", "Forest", "Forest"], &["Grow Wide"]);
    let lands_before = st.zones.battlefield.len();
    let hand_before = st.hand(0).len();
    cast(&mut st, "Grow Wide", |_| true);
    resolve_all(&mut st);
    assert_eq!(st.zones.battlefield.len(), lands_before + 1);
    assert_eq!(st.hand(0).len(), hand_before - 1 + 1);
    let new_land = *st.zones.battlefield.last().unwrap();
    assert!(st.obj(new_land).tapped);
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

/// ETB trigger (rule 603.6a) and "you may" draw.
#[test]
fn etb_draw() {
    let d = defs();
    let mut st = setup(&d, &["Forest", "Forest"], &["Elf Scout"]);
    let h = st.hand(0).len();
    cast(&mut st, "Elf Scout", |_| true);
    resolve_all(&mut st);
    assert_eq!(st.hand(0).len(), h - 1 + 1);
}

/// Treasure tokens are created and their sacrifice mana ability is used by the solver.
#[test]
fn treasure_mana() {
    let d = defs();
    let mut st = setup(&d, &["Mountain", "Mountain"], &["Pirate Haul", "Widget"]);
    cast(&mut st, "Pirate Haul", |_| true);
    resolve_all(&mut st);
    assert_eq!(on_battlefield(&st, "Treasure").len(), 2);
    // Widget costs {3}: needs both Treasures + ... only 2 treasures and 0 untapped lands -> not castable.
    assert!(!st
        .legal_actions()
        .iter()
        .any(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Widget")));
    let m = on_battlefield(&st, "Mountain")[0];
    st.obj_mut(m).tapped = false;
    cast(&mut st, "Widget", |_| true);
    assert!(
        on_battlefield(&st, "Treasure").is_empty(),
        "treasures sacrificed for mana"
    );
    resolve_all(&mut st);
    assert_eq!(on_battlefield(&st, "Widget").len(), 1);
}

/// Cost reduction static ability and "tap an untapped artifact: add {U}" (granted mana option).
#[test]
fn cost_reduction_and_tap_artifacts() {
    let d = defs();
    let mut st = setup(
        &d,
        &["Foundry", "Island", "Artificer Lord", "Widget"],
        &["Widget"],
    );
    let w = in_hand(&st, 0, "Widget").unwrap();
    assert_eq!(st.spell_cost(0, w, 0, 0).to_string(), "{2}");
    // Mana: Island + tap Foundry (artifact) + tap Widget (artifact) via the Lord = 3 >= 2.
    cast(&mut st, "Widget", |_| true);
    resolve_all(&mut st);
    assert_eq!(on_battlefield(&st, "Widget").len(), 2);
}

/// Cast trigger creating a token with flying; CDA counts artifacts.
#[test]
fn cast_trigger_tokens_and_cda() {
    let d = defs();
    let mut st = setup(
        &d,
        &["Thopter Maker", "Island", "Island", "Island", "Golem Count"],
        &["Widget"],
    );
    cast(&mut st, "Widget", |_| true);
    resolve_all(&mut st);
    let thopters = on_battlefield(&st, "Thopter");
    assert_eq!(thopters.len(), 1);
    assert!(st.has_kw(thopters[0], mtg_engine::behavior::Keyword::Flying));
    let g = on_battlefield(&st, "Golem Count")[0];
    // Artifacts: Golem, Widget, Thopter token = 3.
    assert_eq!(st.chars(g).power, 3);
}

/// Prowess: +1/+1 until end of turn when you cast a noncreature spell.
#[test]
fn prowess() {
    let d = defs();
    let mut st = setup(&d, &["Monk", "Mountain", "Forest"], &["Shock Bolt"]);
    cast(
        &mut st,
        "Shock Bolt",
        |a| matches!(a, Action::Cast { targets, .. } if targets == &vec![Target::Player(1)]),
    );
    resolve_all(&mut st);
    let m = on_battlefield(&st, "Monk")[0];
    assert_eq!(st.chars(m).power, 2);
    pass_until(&mut st, Step::Upkeep, 3);
    assert_eq!(st.chars(m).power, 1, "pump ends at cleanup");
}

/// Modal spell: choose a mode at cast.
#[test]
fn modal_spell() {
    let d = defs();
    let mut st = setup(&d, &["Forest"], &["Choice Charm"]);
    cast(&mut st, "Choice Charm", |a| {
        matches!(a, Action::Cast { mode: 0, .. })
    });
    resolve_all(&mut st);
    assert_eq!(st.player(0).life, 44);
}

/// Scry 2 then draw (choices one at a time).
#[test]
fn scry_then_draw() {
    let d = defs();
    let mut st = setup(&d, &["Island"], &["Peek"]);
    let h = st.hand(0).len();
    cast(&mut st, "Peek", |_| true);
    resolve_all(&mut st);
    assert_eq!(st.hand(0).len(), h);
}

/// Cycling from hand.
#[test]
fn cycling() {
    let d = defs();
    let mut st = setup(&d, &["Forest", "Forest"], &["Cycler"]);
    let h = st.hand(0).len();
    let a = st
        .legal_actions()
        .into_iter()
        .find(|a| matches!(a, Action::Activate { source, .. } if st.name(*source) == "Cycler"))
        .unwrap();
    st.apply(a).unwrap();
    resolve_all(&mut st);
    assert_eq!(st.hand(0).len(), h, "discard Cycler, draw one");
    assert!(st.zones.graveyard[0]
        .iter()
        .any(|&c| st.name(c) == "Cycler"));
}

/// Counterspell: counter target spell (own spell, solo test).
#[test]
fn counterspell() {
    let d = defs();
    let mut st = setup(
        &d,
        &["Island", "Island", "Mountain"],
        &["No Way", "Shock Bolt"],
    );
    cast(
        &mut st,
        "Shock Bolt",
        |a| matches!(a, Action::Cast { targets, .. } if targets == &vec![Target::Player(1)]),
    );
    cast(&mut st, "No Way", |_| true);
    resolve_all(&mut st);
    assert_eq!(st.player(1).life, 40, "bolt was countered");
}
