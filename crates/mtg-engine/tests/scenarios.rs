//! Rules scenario tests. Each test cites the Comprehensive Rules section it encodes.
use mtg_engine::testkit::*;
use mtg_engine::*;

fn std_defs() -> Defs {
    Defs::new(vec![
        basic("Forest"),
        basic("Mountain"),
        basic("Island"),
        card(
            "Grizzly Bears",
            "{1}{G}",
            "Creature — Bear",
            "",
            Some(("2", "2")),
        ),
        card(
            "Hill Giant",
            "{3}{R}",
            "Creature — Giant",
            "",
            Some(("3", "3")),
        ),
        card(
            "Goblin Guide",
            "{R}",
            "Creature — Goblin",
            "Haste",
            Some(("2", "2")),
        ),
        card(
            "Elf Lord",
            "{1}{G}{G}",
            "Legendary Creature — Elf Warrior",
            "Trample",
            Some(("3", "3")),
        ),
        card(
            "Big Commander",
            "{G}",
            "Legendary Creature — Beast",
            "Haste, trample",
            Some(("11", "11")),
        ),
        card(
            "Strike Knight",
            "{2}",
            "Creature — Knight",
            "First strike",
            Some(("2", "1")),
        ),
        card(
            "Death Adder",
            "{1}",
            "Creature — Snake",
            "Deathtouch, trample",
            Some(("3", "1")),
        ),
        card(
            "Leech",
            "{1}",
            "Creature — Leech",
            "Lifelink, haste",
            Some(("2", "2")),
        ),
        card(
            "Blight Rat",
            "{1}",
            "Creature — Rat",
            "Infect, haste",
            Some(("5", "5")),
        ),
        card(
            "Sky Drake",
            "{2}{U}",
            "Creature — Drake",
            "Flying",
            Some(("2", "2")),
        ),
        card("Mana Rock", "{1}", "Artifact", "{T}: Add {C}{C}.", None),
        card(
            "Prism",
            "{2}",
            "Artifact",
            "{T}: Add one mana of any color.",
            None,
        ),
        card(
            "Pain Land",
            "",
            "Land",
            "{T}: Add {C}.\n{T}: Add {R} or {G}. This land deals 1 damage to you.",
            None,
        ),
        card(
            "Tapped Land",
            "",
            "Land",
            "This land enters tapped.\n{T}: Add {G}.",
            None,
        ),
        card(
            "Blade",
            "{1}",
            "Artifact — Equipment",
            "Equipped creature gets +2/+0.\nEquip {1}",
            None,
        ),
        card(
            "Banner",
            "{3}",
            "Artifact",
            "Creatures you control get +1/+1.",
            None,
        ),
        card("Big X", "{X}{G}", "Creature — Ooze", "", Some(("1", "1"))),
        card(
            "Inert Sorcery",
            "{G}",
            "Sorcery",
            "Exchange control of two target creatures.",
            None,
        ),
    ])
}

fn cfg(seed: u64) -> GameConfig {
    GameConfig {
        seed,
        ..Default::default()
    }
}

fn forests_and(defs: &Defs, extra: &[(&str, usize)]) -> Vec<DefIdx> {
    let mut lib = vec![];
    for (n, k) in extra {
        lib.extend(defs.many(n, *k));
    }
    let rest = 99 - lib.len();
    lib.extend(defs.many("Forest", rest));
    lib
}

/// Rule 103.5c (Commander): the first mulligan is free. London mulligan: draw 7, bottom N.
#[test]
fn free_first_mulligan_then_london() {
    let d = std_defs();
    let mut st = goldfish(&d, &["Big Commander"], forests_and(&d, &[]), 1, cfg(1));
    assert!(matches!(st.pending, Pending::Mulligan { player: 0 }));
    st.apply(Action::Mulligan).unwrap();
    assert_eq!(st.hand(0).len(), 7);
    st.apply(Action::Mulligan).unwrap();
    st.apply(Action::Keep).unwrap();
    // Second mulligan: bottom 1 card.
    assert!(matches!(
        st.pending,
        Pending::Bottom {
            player: 0,
            remaining: 1
        }
    ));
    let c = st.hand(0)[0];
    st.apply(Action::Bottom(c)).unwrap();
    assert_eq!(st.hand(0).len(), 6);
    assert_eq!(st.library(0).len(), 93);
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

/// Rule 305.2: one land per turn. Rule 302.6: summoning sickness.
#[test]
fn land_per_turn_and_summoning_sickness() {
    let d = std_defs();
    let mut st = goldfish(
        &d,
        &["Big Commander"],
        forests_and(&d, &[("Grizzly Bears", 10)]),
        1,
        cfg(2),
    );
    set_library_top(
        &mut st,
        0,
        &[d.idx("Forest"), d.idx("Forest"), d.idx("Grizzly Bears")],
    );
    st.apply(Action::Keep).unwrap();
    pass_until(&mut st, Step::Main1, 1);
    let acts = st.legal_actions();
    let land = find(&acts, |a| matches!(a, Action::PlayLand { .. }))
        .unwrap()
        .clone();
    st.apply(land).unwrap();
    assert!(
        find(&st.legal_actions(), |a| matches!(
            a,
            Action::PlayLand { .. }
        ))
        .is_none(),
        "second land must not be playable"
    );
    // One Forest: the commander ({G}) is castable, bears ({1}{G}) are not.
    let acts = st.legal_actions();
    assert!(find(
        &acts,
        |a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Grizzly Bears")
    )
    .is_none());
    assert!(find(
        &acts,
        |a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Big Commander")
    )
    .is_some());
    pass_until(&mut st, Step::Main1, 2);
    let land = find(&st.legal_actions(), |a| {
        matches!(a, Action::PlayLand { .. })
    })
    .unwrap()
    .clone();
    st.apply(land).unwrap();
    let bears = in_hand(&st, 0, "Grizzly Bears").unwrap();
    st.apply(Action::Cast {
        card: bears,
        face: 0,
        x: 0,
        targets: vec![],
        mode: 0,
        alt: 0,
    })
    .unwrap();
    st.apply(Action::PassPriority).unwrap(); // resolves (single active player)
    let b = on_battlefield(&st, "Grizzly Bears")[0];
    assert!(st.summoning_sick(b));
    pass_until(&mut st, Step::Main1, 3);
    assert!(!st.summoning_sick(b));
}

/// Rule 903.8: commander tax of {2} per previous cast from the command zone.
/// Rule 903.9a: a commander put into a graveyard may be moved to the command zone.
#[test]
fn commander_tax_and_return() {
    let d = std_defs();
    let mut st = goldfish(&d, &["Big Commander"], forests_and(&d, &[]), 1, cfg(3));
    st.apply(Action::Keep).unwrap();
    pass_until(&mut st, Step::Main1, 1);
    let land = find(&st.legal_actions(), |a| {
        matches!(a, Action::PlayLand { .. })
    })
    .unwrap()
    .clone();
    st.apply(land).unwrap();
    let cmd = st.zones.command[0];
    st.apply(Action::Cast {
        card: cmd,
        face: 0,
        x: 0,
        targets: vec![],
        mode: 0,
        alt: 0,
    })
    .unwrap();
    st.apply(Action::PassPriority).unwrap();
    let c = on_battlefield(&st, "Big Commander")[0];
    // Kill it directly (no removal spells exist yet): mark lethal damage and run SBAs.
    st.obj_mut(c).damage = 20;
    st.apply(Action::PassPriority).unwrap_or(());
    // Advance until the commander-zone choice appears.
    for _ in 0..50 {
        if matches!(st.pending, Pending::CommanderToCommandZone { .. }) {
            break;
        }
        let a = default_action(&st);
        st.apply(a).unwrap();
    }
    assert!(matches!(
        st.pending,
        Pending::CommanderToCommandZone { player: 0, .. }
    ));
    st.apply(Action::ChooseOption(1)).unwrap();
    assert_eq!(st.zones.command.len(), 1);
    assert_eq!(st.player(0).commander_casts[0], 1);
    let cmd = st.zones.command[0];
    assert_eq!(st.spell_cost(0, cmd, 0, 0).to_string(), "{2}{G}");
    assert!(
        st.check_invariants().is_empty(),
        "{:?}",
        st.check_invariants()
    );
}

/// Rule 903.10a: 21 or more combat damage from one commander loses the game.
#[test]
fn commander_damage_kills() {
    let d = std_defs();
    let mut st = goldfish(
        &d,
        &["Big Commander"],
        forests_and(&d, &[]),
        1,
        GameConfig {
            starting_life: 100,
            ..cfg(4)
        },
    );
    st.apply(Action::Keep).unwrap();
    for turn in 1..=2 {
        pass_until(&mut st, Step::Main1, turn);
        if let Some(l) = find(&st.legal_actions(), |a| {
            matches!(a, Action::PlayLand { .. })
        })
        .cloned()
        {
            st.apply(l).unwrap();
        }
        if let Some(c) = find(&st.legal_actions(), |a| matches!(a, Action::Cast { .. })).cloned() {
            st.apply(c).unwrap();
            st.apply(Action::PassPriority).unwrap();
        }
        pass_until(&mut st, Step::BeginCombat, turn);
        st.apply(Action::PassPriority).unwrap();
        let atk = find(&st.legal_actions(), |a| matches!(a, Action::Attack { .. }))
            .unwrap()
            .clone();
        st.apply(atk).unwrap();
        st.apply(Action::FinishDeclaration).unwrap();
    }
    pass_until(&mut st, Step::Main2, 2);
    assert_eq!(st.player(1).life, 100 - 22);
    assert!(
        st.player(1).lost,
        "22 commander damage must eliminate the player"
    );
    assert!(st.is_over());
    assert_eq!(
        st.result.as_ref().unwrap().outcome,
        GameOutcome::Win { player: 0 }
    );
}

fn battlefield_setup(d: &Defs, mine: &[&str], theirs: &[&str]) -> GameState {
    // Two active players; put creatures directly onto the battlefield.
    let setups = vec![
        PlayerSetup {
            name: "A".into(),
            kind: PlayerKind::Active,
            commanders: vec![],
            library: d.many("Forest", 60),
        },
        PlayerSetup {
            name: "B".into(),
            kind: PlayerKind::Active,
            commanders: vec![],
            library: d.many("Forest", 60),
        },
    ];
    let mut st = GameState::new(cfg(9), d.defs.clone(), setups);
    st.apply(Action::Keep).unwrap();
    st.apply(Action::Keep).unwrap();
    for (p, names) in [(0u8, mine), (1u8, theirs)] {
        for n in names {
            let id = st.create_object_for_test(d.idx(n), p, Zone::Battlefield);
            st.zones.battlefield.push(id);
            st.obj_mut(id).controlled_since = 0;
        }
    }
    st
}

fn attack_with(st: &mut GameState, names: &[&str]) {
    pass_until(st, Step::BeginCombat, 1);
    while st.turn.step != Step::DeclareAttackers
        || !matches!(st.pending, Pending::DeclareAttackers { .. })
    {
        st.apply(Action::PassPriority).unwrap();
    }
    for n in names {
        let a = find(&st.legal_actions(), |a| matches!(a, Action::Attack { attacker, target: AttackTarget::Player(1) } if st.name(*attacker) == *n)).unwrap().clone();
        st.apply(a).unwrap();
    }
    st.apply(Action::FinishDeclaration).unwrap();
    // Both players pass in declare attackers step.
    while !matches!(st.pending, Pending::DeclareBlockers { .. }) {
        st.apply(Action::PassPriority).unwrap();
    }
}

fn block(st: &mut GameState, blocker: &str, attacker: &str) {
    let a = find(&st.legal_actions(), |a| matches!(a, Action::Block { blocker: b, attacker: at } if st.name(*b) == blocker && st.name(*at) == attacker)).cloned();
    st.apply(a.unwrap_or_else(|| panic!("{blocker} cannot block {attacker}")))
        .unwrap();
}

fn to_end_of_combat(st: &mut GameState) {
    for _ in 0..100 {
        if st.turn.step == Step::EndCombat || st.turn.step == Step::Main2 || st.is_over() {
            return;
        }
        let a = default_action(st);
        st.apply(a).unwrap();
    }
}

/// Rule 510.4: first strike damage is dealt before regular damage.
#[test]
fn first_strike_kills_before_damage() {
    let d = std_defs();
    let mut st = battlefield_setup(&d, &["Grizzly Bears"], &["Strike Knight"]);
    attack_with(&mut st, &["Grizzly Bears"]);
    block(&mut st, "Strike Knight", "Grizzly Bears");
    st.apply(Action::FinishDeclaration).unwrap();
    to_end_of_combat(&mut st);
    // Knight (2/1 first strike) kills the Bears (2/2) and survives.
    assert!(on_battlefield(&st, "Grizzly Bears").is_empty());
    assert_eq!(on_battlefield(&st, "Strike Knight").len(), 1);
}

/// Rule 702.2c + 702.19c: with deathtouch, 1 damage is lethal for trample assignment.
#[test]
fn deathtouch_trample() {
    let d = std_defs();
    let mut st = battlefield_setup(&d, &["Death Adder"], &["Hill Giant"]);
    attack_with(&mut st, &["Death Adder"]);
    block(&mut st, "Hill Giant", "Death Adder");
    st.apply(Action::FinishDeclaration).unwrap();
    to_end_of_combat(&mut st);
    assert_eq!(
        st.player(1).life,
        40 - 2,
        "1 to the blocker, 2 trample over"
    );
    assert!(on_battlefield(&st, "Hill Giant").is_empty());
}

/// Rule 702.15b lifelink; 702.90b infect damage to players is poison counters.
#[test]
fn lifelink_and_infect() {
    let d = std_defs();
    let mut st = battlefield_setup(&d, &["Leech", "Blight Rat"], &[]);
    pass_until(&mut st, Step::BeginCombat, 1);
    st.apply(Action::PassPriority).unwrap();
    st.apply(Action::PassPriority).unwrap();
    for n in ["Leech", "Blight Rat"] {
        let a = find(&st.legal_actions(), |a| matches!(a, Action::Attack { attacker, target: AttackTarget::Player(1) } if st.name(*attacker) == n)).unwrap().clone();
        st.apply(a).unwrap();
    }
    st.apply(Action::FinishDeclaration).unwrap();
    to_end_of_combat(&mut st);
    assert_eq!(st.player(0).life, 42);
    assert_eq!(st.player(1).life, 38);
    assert_eq!(st.player(1).poison, 5);
}

/// Rule 702.9b: flying creatures can be blocked only by flying or reach.
#[test]
fn flying_evasion() {
    let d = std_defs();
    let mut st = battlefield_setup(&d, &["Sky Drake"], &["Grizzly Bears"]);
    attack_with(&mut st, &["Sky Drake"]);
    assert!(find(&st.legal_actions(), |a| matches!(a, Action::Block { .. })).is_none());
}

/// Equipment static bonus (rule 301.5) and anthem (rule 613.4c layer 7c).
#[test]
fn equipment_and_anthem() {
    let d = std_defs();
    let mut st = battlefield_setup(&d, &["Grizzly Bears", "Blade", "Banner", "Forest"], &[]);
    pass_until(&mut st, Step::Main1, 1);
    let eq = find(&st.legal_actions(), |a| {
        matches!(a, Action::Activate { .. })
    })
    .unwrap()
    .clone();
    st.apply(eq).unwrap();
    st.apply(Action::PassPriority).unwrap();
    st.apply(Action::PassPriority).unwrap();
    let b = on_battlefield(&st, "Grizzly Bears")[0];
    let c = st.chars(b);
    assert_eq!(
        (c.power, c.toughness),
        (5, 3),
        "2/2 +2/+0 (Blade) +1/+1 (Banner)"
    );
    assert!(st.explain(b).contains("+2/+0 from Blade"));
}

/// Rule 704.5j legend rule: controller chooses one.
#[test]
fn legend_rule() {
    let d = std_defs();
    let mut st = battlefield_setup(&d, &["Elf Lord", "Elf Lord"], &[]);
    pass_until(&mut st, Step::Upkeep, 1);
    // SBA check happens before priority.
    for _ in 0..5 {
        if matches!(st.pending, Pending::LegendRule { .. }) {
            break;
        }
        let a = default_action(&st);
        st.apply(a).unwrap();
    }
    assert!(
        matches!(st.pending, Pending::LegendRule { player: 0, .. }),
        "{:?}",
        st.pending
    );
    st.apply(Action::ChooseOption(0)).unwrap();
    assert_eq!(on_battlefield(&st, "Elf Lord").len(), 1);
}

/// Mana: pain land prefers the painless ability; enters-tapped land; X costs.
#[test]
fn mana_abilities() {
    let d = std_defs();
    let mut st = battlefield_setup(&d, &["Pain Land", "Mana Rock"], &[]);
    pass_until(&mut st, Step::Main1, 1);
    let pay = st
        .find_payment(0, &mtg_cards::ManaCost::parse("{1}{G}").unwrap())
        .unwrap();
    assert_eq!(pay.ability_life, 1, "G must come from the pain land");
    let pay = st
        .find_payment(0, &mtg_cards::ManaCost::parse("{2}").unwrap())
        .unwrap();
    assert_eq!(pay.ability_life, 0, "generic paid by the rock without pain");
    assert!(d.defs[d.idx("Tapped Land") as usize].front().enters_tapped);
    assert_eq!(d.defs[d.idx("Pain Land") as usize].tier, Tier::B);
    assert_eq!(d.defs[d.idx("Inert Sorcery") as usize].tier, Tier::C);
    assert_eq!(d.defs[d.idx("Grizzly Bears") as usize].tier, Tier::A);
}

/// Rule 704.5b: a player who attempted to draw from an empty library loses.
#[test]
fn decking_loses() {
    let d = std_defs();
    let mut st = goldfish(&d, &["Big Commander"], d.many("Forest", 8), 1, cfg(5));
    st.apply(Action::Keep).unwrap();
    for _ in 0..1000 {
        if st.is_over() {
            break;
        }
        let a = default_action(&st);
        st.apply(a).unwrap();
    }
    assert!(st.player(0).lost);
    assert_eq!(
        st.player(0).loss_reason.as_deref(),
        Some("drew from an empty library")
    );
}

/// Rule 514.1: cleanup discard to maximum hand size (7).
#[test]
fn cleanup_discard() {
    let d = std_defs();
    let mut st = goldfish(
        &d,
        &["Big Commander"],
        forests_and(&d, &[("Hill Giant", 40)]),
        1,
        cfg(6),
    );
    st.apply(Action::Keep).unwrap();
    let mut discards = 0;
    for _ in 0..200 {
        if st.player(0).turns_taken > 3 {
            break;
        }
        if let Pending::Discard { .. } = st.pending {
            discards += 1;
        }
        let a = default_action(&st);
        st.apply(a).unwrap();
        assert!(st.hand(0).len() <= 8);
    }
    assert!(discards > 0);
}
