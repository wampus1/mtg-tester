//! One scenario per DSL effect primitive, so every primitive a tier-A card relies on is tested.
use mtg_engine::behavior::Tier;
use mtg_engine::testkit::*;
use mtg_engine::*;

struct Case {
    text: &'static str,
    kind: &'static str,
    /// Extra permanents for player 0 / player 1.
    mine: &'static [&'static str],
    theirs: &'static [&'static str],
    /// Prefer a cast action whose first target is controlled by player 1 (opponent's stuff), if any.
    target_opponent: bool,
    check: fn(&GameState, &Before) -> Result<(), String>,
}

struct Before {
    hand: usize,
    library: usize,
    graveyard: usize,
    battlefield_mine: usize,
    battlefield_theirs: usize,
    life: [i32; 2],
}

fn snapshot(st: &GameState) -> Before {
    Before {
        hand: st.hand(0).len(),
        library: st.library(0).len(),
        graveyard: st.zones.graveyard[0].len(),
        battlefield_mine: st.battlefield_of(0).count(),
        battlefield_theirs: st.battlefield_of(1).count(),
        life: [st.player(0).life, st.player(1).life],
    }
}

fn base_cards() -> Vec<mtg_cards::Card> {
    vec![
        basic("Forest"),
        card("Bear", "{1}{G}", "Creature — Bear", "", Some(("2", "2"))),
        card("Rock", "{2}", "Artifact", "", None),
        card(
            "Big Bear",
            "{4}{G}",
            "Creature — Bear",
            "",
            Some(("4", "4")),
        ),
    ]
}

fn run(case: &Case) {
    let mut cards = base_cards();
    cards.push(card(
        "Subject",
        "{G}",
        case.kind,
        case.text,
        if case.kind.contains("Creature") {
            Some(("1", "1"))
        } else {
            None
        },
    ));
    let d = Defs::new(cards);
    let subject = &d.defs[d.idx("Subject") as usize];
    assert_eq!(
        subject.tier,
        Tier::A,
        "'{}' should compile exactly: {:?}",
        case.text,
        subject.faces[0].lines
    );
    let mut lib = d.many("Forest", 40);
    lib.extend(d.many("Bear", 10));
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
            seed: 5,
            ..Default::default()
        },
        d.defs.clone(),
        setups,
    );
    st.apply(Action::Keep).unwrap();
    st.apply(Action::Keep).unwrap();
    for (p, names) in [(0u8, case.mine), (1u8, case.theirs)] {
        let mut all: Vec<&str> = names.to_vec();
        if p == 0 {
            all.extend(["Forest"; 6]);
        }
        for n in all {
            let id = st.create_object_for_test(d.idx(n), p, Zone::Battlefield);
            st.zones.battlefield.push(id);
            st.players[p as usize].starting_cards += 1;
        }
    }
    // A graveyard card for recursion effects.
    let g = st.create_object_for_test(d.idx("Bear"), 0, Zone::Graveyard(0));
    st.zones.graveyard[0].push(g);
    st.players[0].starting_cards += 1;
    let s = st.create_object_for_test(d.idx("Subject"), 0, Zone::Hand(0));
    st.zones.hand[0].push(s);
    st.players[0].starting_cards += 1;
    pass_until(&mut st, Step::Main1, 1);
    let before = snapshot(&st);
    let acts = st.legal_actions();
    let casts: Vec<&Action> = acts
        .iter()
        .filter(|a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Subject"))
        .collect();
    assert!(!casts.is_empty(), "'{}' not castable", case.text);
    let pick = casts
        .iter()
        .find(|a| match a {
            Action::Cast { targets, .. } => match targets.first() {
                Some(Target::Object(o)) => {
                    (st.obj(*o).controller == 1) == case.target_opponent
                        && st.obj(*o).zone == Zone::Battlefield
                        || matches!(st.obj(*o).zone, Zone::Graveyard(_))
                }
                Some(Target::Player(p)) => (*p == 1) == case.target_opponent,
                _ => true,
            },
            _ => false,
        })
        .copied()
        .unwrap_or(casts[0])
        .clone();
    st.apply(pick).unwrap();
    // Resolve, answering choices with the first option (but finishing optional picks only when forced).
    for _ in 0..100 {
        match &st.pending {
            Pending::Priority { .. } if !st.zones.stack.is_empty() => {
                st.apply(Action::PassPriority).unwrap()
            }
            Pending::Priority { .. } => break,
            Pending::YesNo { .. } => st.apply(Action::ChooseOption(1)).unwrap(),
            _ => {
                let acts = st.legal_actions();
                let a = acts
                    .iter()
                    .find(|a| !matches!(a, Action::FinishDeclaration | Action::PassPriority))
                    .cloned()
                    .unwrap_or(acts[0].clone());
                st.apply(a).unwrap();
            }
        }
    }
    if let Err(e) = (case.check)(&st, &before) {
        panic!("'{}': {e}", case.text);
    }
    let inv = st.check_invariants();
    assert!(inv.is_empty(), "'{}': invariants {inv:?}", case.text);
}

macro_rules! ensure {
    ($c:expr, $($m:tt)*) => { if !$c { return Err(format!($($m)*)); } };
}

#[test]
fn primitives() {
    let sorc = "Sorcery";
    let cases = [
        Case { text: "Destroy target creature.", kind: sorc, mine: &[], theirs: &["Bear"], target_opponent: true, check: |st, b| { ensure!(st.battlefield_of(1).count() + 1 == b.battlefield_theirs, "not destroyed"); Ok(()) } },
        Case { text: "Exile target artifact.", kind: sorc, mine: &[], theirs: &["Rock"], target_opponent: true, check: |st, _| { ensure!(st.zones.exile.len() == 1, "not exiled"); Ok(()) } },
        Case { text: "Return target creature to its owner's hand.", kind: sorc, mine: &[], theirs: &["Bear"], target_opponent: true, check: |st, _| { ensure!(st.hand(1).iter().any(|&c| st.name(c) == "Bear"), "not bounced"); Ok(()) } },
        Case { text: "Destroy all creatures.", kind: sorc, mine: &["Bear"], theirs: &["Bear", "Big Bear"], target_opponent: false, check: |st, _| { ensure!(st.zones.battlefield.iter().all(|&c| !st.is_creature(c)), "creatures remain"); Ok(()) } },
        Case { text: "Each opponent sacrifices a creature.", kind: sorc, mine: &[], theirs: &["Bear"], target_opponent: false, check: |st, b| { ensure!(st.battlefield_of(1).count() + 1 == b.battlefield_theirs, "no sacrifice"); Ok(()) } },
        Case { text: "Target player discards two cards.", kind: sorc, mine: &[], theirs: &[], target_opponent: true, check: |st, _| { ensure!(st.hand(1).len() == 5, "hand {}", st.hand(1).len()); Ok(()) } },
        Case { text: "Mill three cards.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.zones.graveyard[0].len() == b.graveyard + 3 + 1, "graveyard {}", st.zones.graveyard[0].len()); Ok(()) } },
        Case { text: "Surveil 2.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.zones.graveyard[0].len() >= b.graveyard + 1 + 1, "no surveil to graveyard"); Ok(()) } },
        Case { text: "Put two +1/+1 counters on target creature.", kind: sorc, mine: &["Bear"], theirs: &[], target_opponent: false, check: |st, _| { let b = on_battlefield(st, "Bear")[0]; ensure!(st.chars(b).power == 4, "power {}", st.chars(b).power); Ok(()) } },
        Case { text: "Tap target creature.", kind: sorc, mine: &[], theirs: &["Bear"], target_opponent: true, check: |st, _| { let b = on_battlefield(st, "Bear")[0]; ensure!(st.obj(b).tapped, "not tapped"); Ok(()) } },
        Case { text: "Untap all lands you control.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, _| { ensure!(st.battlefield_of(0).all(|c| !st.obj(c).tapped), "tapped land"); Ok(()) } },
        Case { text: "Return target creature card from your graveyard to your hand.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.hand(0).len() == b.hand, "hand {} vs {}", st.hand(0).len(), b.hand); Ok(()) } },
        Case { text: "You may put a land card from your hand onto the battlefield.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.battlefield_of(0).count() == b.battlefield_mine + 1, "no land"); Ok(()) } },
        Case { text: "You may play an additional land this turn.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, _| { ensure!(st.player(0).land_plays_allowed == 2, "plays {}", st.player(0).land_plays_allowed); Ok(()) } },
        Case { text: "Add {G}{G}{G}.", kind: "Instant", mine: &[], theirs: &[], target_opponent: false, check: |st, _| { ensure!(st.player(0).pool.len() == 3, "pool {}", st.player(0).pool.len()); Ok(()) } },
        Case { text: "Subject deals 2 damage to each creature.", kind: sorc, mine: &["Bear"], theirs: &["Big Bear"], target_opponent: false, check: |st, _| { ensure!(on_battlefield(st, "Bear").is_empty() && on_battlefield(st, "Big Bear").len() == 1, "wrong deaths"); Ok(()) } },
        Case { text: "Each opponent loses 2 life and you gain 2 life.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.player(1).life == b.life[1] - 2 && st.player(0).life == b.life[0] + 2, "life"); Ok(()) } },
        Case { text: "Target player draws two cards.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.hand(0).len() == b.hand - 1 + 2, "hand"); Ok(()) } },
        Case { text: "Draw three cards, then put two cards from your hand on top of your library in any order.", kind: "Instant", mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.hand(0).len() == b.hand - 1 + 1 && st.library(0).len() == b.library - 1, "brainstorm hand {} lib {}", st.hand(0).len(), st.library(0).len()); Ok(()) } },
        Case { text: "Draw two cards, then discard a card.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.hand(0).len() == b.hand - 1 + 1, "loot"); Ok(()) } },
        Case { text: "Target creature gets +3/+3 until end of turn.", kind: "Instant", mine: &["Bear"], theirs: &[], target_opponent: false, check: |st, _| { let b = on_battlefield(st, "Bear")[0]; ensure!(st.chars(b).power == 5, "pump"); Ok(()) } },
        Case { text: "Create a Food token.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, _| { ensure!(on_battlefield(st, "Food").len() == 1, "no food"); Ok(()) } },
        Case { text: "Search your library for a creature card, reveal it, put it into your hand, then shuffle.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.hand(0).iter().any(|&c| st.name(c) == "Bear") && st.hand(0).len() == b.hand, "tutor"); Ok(()) } },
        Case { text: "Scry 1.", kind: sorc, mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.library(0).len() == b.library, "scry changed library size"); Ok(()) } },
        Case { text: "When this creature enters, you gain 3 life.", kind: "Creature — Cleric", mine: &[], theirs: &[], target_opponent: false, check: |st, b| { ensure!(st.player(0).life == b.life[0] + 3, "etb life"); Ok(()) } },
        Case { text: "When this creature enters, destroy target artifact an opponent controls.", kind: "Creature — Shaman", mine: &[], theirs: &["Rock"], target_opponent: false, check: |st, _| { ensure!(on_battlefield(st, "Rock").is_empty(), "etb destroy"); Ok(()) } },
    ];
    for c in &cases {
        run(c);
    }
}
