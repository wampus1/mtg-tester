//! Pilot benchmark suite (spec 7.4): fixed positions with a known best decision. Each position is
//! built from synthetic cards; the pilot's choice is checked against the expected decision.
use crate::heuristic::HeuristicPilot;
use crate::pilot::{Pilot, PilotContext};
use mtg_engine::testkit::{basic, card};
use mtg_engine::*;
use serde::Serialize;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize)]
pub struct BenchResult {
    pub id: String,
    pub skill: String,
    pub passed: bool,
    pub chose: String,
    pub expected: String,
}

struct Pos {
    id: &'static str,
    skill: &'static str,
    mine: Vec<&'static str>,
    theirs: Vec<&'static str>,
    hand: Vec<&'static str>,
    /// Advance to this step of the deck's first turn (Main1 by default).
    step: Step,
    /// Opponent is a real (active) player rather than a goldfish dummy.
    opponent_active: bool,
    opp_life: i32,
    /// Turns the pilot has taken at the decision (game phase depends on it).
    turns: u32,
    expected: &'static str,
    check: fn(&GameState, &Action) -> bool,
}

fn cards() -> Vec<mtg_cards::Card> {
    vec![
        basic("Forest"),
        basic("Island"),
        basic("Mountain"),
        card("Grove Bear", "{1}{G}", "Creature — Bear", "", Some(("2", "2"))),
        card("Sky Spirit", "{U}{U}", "Creature — Spirit", "Flying", Some(("2", "1"))),
        card("Grow Path", "{1}{G}", "Sorcery", "Search your library for a basic land card, put it onto the battlefield tapped, then shuffle.", None),
        card("Wrath Wave", "{2}{G}{G}", "Sorcery", "Destroy all creatures.", None),
        card("War Banner", "{3}", "Artifact", "Creatures you control get +1/+1.", None),
        card("Ogre", "{3}{G}", "Creature — Ogre", "", Some(("4", "4"))),
        card("Imp", "{1}", "Creature — Imp", "", Some(("1", "1"))),
        card("Tiny Elf", "{G}", "Creature — Elf", "", Some(("1", "1"))),
        card("Blade", "{1}", "Artifact — Equipment", "Equipped creature gets +3/+0.\nEquip {1}", None),
        card("No Spell", "{U}{U}", "Instant", "Counter target spell.", None),
        card("Bolt", "{R}", "Instant", "Bolt deals 3 damage to any target.", None),
        card("War Cry", "{2}{R}", "Sorcery", "Creatures you control get +2/+0 until end of turn.", None),
        card("Rush Raptor", "{2}{R}", "Creature — Dinosaur", "Haste", Some(("3", "2"))),
        card("Elder Dragon", "{4}{R}{R}", "Legendary Creature — Dragon", "Flying", Some(("6", "6"))),
    ]
}

fn positions() -> Vec<Pos> {
    let is_cast = |st: &GameState, a: &Action, n: &str| matches!(a, Action::Cast { card, .. } if st.name(*card) == n);
    let _ = is_cast;
    vec![
        Pos {
            id: "land-enables-play",
            skill: "mana sequencing",
            mine: vec!["Island"],
            theirs: vec![],
            hand: vec!["Forest", "Island", "Sky Spirit", "Ogre"],
            step: Step::Main1,
            opponent_active: false,
            opp_life: 40,
            turns: 2,
            expected: "play the Island (enables Sky Spirit {U}{U})",
            check: |st, a| matches!(a, Action::PlayLand { card, .. } if st.name(*card) == "Island"),
        },
        Pos {
            id: "ramp-before-bear",
            skill: "early ramp",
            mine: vec!["Forest", "Forest"],
            theirs: vec![],
            hand: vec!["Grow Path", "Grove Bear"],
            step: Step::Main1,
            opponent_active: false,
            opp_life: 40,
            turns: 2,
            expected: "cast Grow Path before the bear on turn 2",
            check: |st, a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Grow Path"),
        },
        Pos {
            id: "no-wrath-when-ahead",
            skill: "sweeper timing",
            mine: vec!["Forest", "Forest", "Forest", "Forest", "Ogre", "Grove Bear"],
            theirs: vec!["Imp"],
            hand: vec!["Wrath Wave"],
            step: Step::Main1,
            opponent_active: true,
            opp_life: 40,
            turns: 2,
            expected: "do not cast Wrath Wave while ahead",
            check: |st, a| !matches!(a, Action::Cast { card, .. } if st.name(*card) == "Wrath Wave"),
        },
        Pos {
            id: "wrath-when-behind",
            skill: "sweeper timing",
            mine: vec!["Forest", "Forest", "Forest", "Forest"],
            theirs: vec!["Ogre", "Ogre", "Elder Dragon"],
            hand: vec!["Wrath Wave"],
            step: Step::Main1,
            opponent_active: true,
            opp_life: 40,
            turns: 2,
            expected: "cast Wrath Wave when far behind",
            check: |st, a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Wrath Wave"),
        },
        Pos {
            id: "anthem-after-creatures",
            skill: "sequencing",
            mine: vec!["Forest", "Forest", "Forest", "Forest"],
            theirs: vec![],
            hand: vec!["War Banner", "Tiny Elf"],
            step: Step::Main1,
            opponent_active: false,
            opp_life: 40,
            turns: 2,
            expected: "cast the creature before the anthem (empty board)",
            check: |st, a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Tiny Elf"),
        },
        Pos {
            id: "use-all-mana",
            skill: "mana efficiency",
            mine: vec!["Forest", "Forest", "Forest", "Forest", "Forest"],
            theirs: vec![],
            hand: vec!["Ogre", "Tiny Elf", "Grove Bear"],
            step: Step::Main1,
            opponent_active: false,
            opp_life: 40,
            turns: 2,
            expected: "cast the 4-drop first (Ogre), then the 1-drop: uses all 5 mana",
            check: |st, a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Ogre"),
        },
        Pos {
            id: "bolt-face-lethal",
            skill: "finishing",
            mine: vec!["Mountain"],
            theirs: vec!["Ogre"],
            hand: vec!["Bolt"],
            step: Step::Main1,
            opponent_active: true,
            opp_life: 3,
            turns: 2,
            expected: "Bolt the opponent at 3 life",
            check: |_, a| matches!(a, Action::Cast { targets, .. } if targets.first() == Some(&Target::Player(1))),
        },
        Pos {
            id: "hold-counter",
            skill: "interaction",
            mine: vec!["Island", "Island"],
            theirs: vec![],
            hand: vec!["No Spell"],
            step: Step::Main1,
            opponent_active: true,
            opp_life: 40,
            turns: 2,
            expected: "do not cast a counterspell with nothing to counter",
            check: |st, a| !matches!(a, Action::Cast { card, .. } if st.name(*card) == "No Spell"),
        },
        Pos {
            id: "equip-attacker",
            skill: "combat prep",
            mine: vec!["Forest", "Forest", "Blade", "Ogre"],
            theirs: vec![],
            hand: vec![],
            step: Step::Main1,
            opponent_active: false,
            opp_life: 40,
            turns: 2,
            expected: "equip the Blade onto the Ogre before combat",
            check: |st, a| matches!(a, Action::Activate { source, targets, .. } if st.name(*source) == "Blade" && matches!(targets.first(), Some(Target::Object(o)) if st.name(*o) == "Ogre")),
        },
        Pos {
            id: "late-threat-over-ramp",
            skill: "game phase",
            mine: vec!["Mountain", "Forest", "Forest", "Ogre", "Ogre"],
            theirs: vec![],
            hand: vec!["Grow Path", "Rush Raptor"],
            step: Step::Main1,
            opponent_active: false,
            opp_life: 12,
            turns: 10,
            expected: "late game, closing: cast the haste creature, not the ramp spell",
            check: |st, a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Rush Raptor"),
        },
        Pos {
            id: "early-ramp-over-threat",
            skill: "game phase",
            mine: vec!["Mountain", "Forest", "Forest"],
            theirs: vec![],
            hand: vec!["Grow Path", "Rush Raptor"],
            step: Step::Main1,
            opponent_active: false,
            opp_life: 40,
            turns: 2,
            expected: "early game: cast the ramp spell before the 3-drop",
            check: |st, a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "Grow Path"),
        },
        Pos {
            id: "pump-for-lethal",
            skill: "conditional tags",
            mine: vec!["Mountain", "Mountain", "Mountain", "Grove Bear", "Grove Bear", "Grove Bear"],
            theirs: vec![],
            hand: vec!["War Cry", "Ogre"],
            step: Step::Main1,
            opponent_active: false,
            opp_life: 12,
            turns: 6,
            expected: "the team pump makes the attack lethal (3 bears x 4 = 12): cast War Cry, not the Ogre",
            check: |st, a| matches!(a, Action::Cast { card, .. } if st.name(*card) == "War Cry"),
        },
    ]
}

/// Run the benchmark suite with a pilot built from a plan (use `tag_brain` to toggle the layer).
pub fn run(tag_brain: bool) -> Vec<BenchResult> {
    let cards = cards();
    let defs: Arc<Vec<CardDef>> =
        Arc::new(cards.iter().map(mtg_engine::behavior::compile).collect());
    let idx = |n: &str| defs.iter().position(|d| d.name == n).unwrap() as u32;
    let mut out = vec![];
    for pos in positions() {
        let lib = vec![idx("Forest"); 40];
        let opp_kind = if pos.opponent_active {
            PlayerKind::Active
        } else {
            PlayerKind::Dummy
        };
        let setups = vec![
            PlayerSetup {
                name: "Pilot".into(),
                kind: PlayerKind::Active,
                commanders: vec![],
                library: lib.clone(),
            },
            PlayerSetup {
                name: "Opponent".into(),
                kind: opp_kind,
                commanders: vec![],
                library: if pos.opponent_active {
                    lib.clone()
                } else {
                    vec![]
                },
            },
        ];
        let mut st = GameState::new(
            GameConfig {
                seed: 1,
                ..Default::default()
            },
            defs.clone(),
            setups,
        );
        st.apply(Action::Keep).unwrap();
        if pos.opponent_active {
            st.apply(Action::Keep).unwrap();
        }
        // Replace the opening hand with the position's hand.
        for c in st.zones.hand[0].clone() {
            st.move_to(c, Zone::Library(0), false);
        }
        for n in &pos.hand {
            let id = st.create_object_for_test(idx(n), 0, Zone::Hand(0));
            st.zones.hand[0].push(id);
            st.players[0].starting_cards += 1;
        }
        for (p, names) in [(0u8, &pos.mine), (1u8, &pos.theirs)] {
            for n in names.iter() {
                let id = st.create_object_for_test(idx(n), p, Zone::Battlefield);
                st.zones.battlefield.push(id);
                st.players[p as usize].starting_cards += 1;
            }
        }
        st.players[1].life = pos.opp_life;
        st.players[1].life_ledger = pos.opp_life - 40;
        // Advance to the step on the pilot's turn 2 (so nothing is summoning sick from setup).
        for _ in 0..500 {
            if st.turn.active == 0
                && st.player(0).turns_taken == 2
                && st.turn.step == pos.step
                && matches!(st.pending, Pending::Priority { player: 0 })
            {
                break;
            }
            let p = st.pending.player().unwrap();
            let acts = st.legal_actions();
            // Before the tested decision, everyone passes / declines (keep the position intact).
            let a = acts
                .iter()
                .find(|a| {
                    matches!(
                        a,
                        Action::PassPriority | Action::FinishDeclaration | Action::Keep
                    )
                })
                .cloned()
                .unwrap_or_else(|| {
                    // Cleanup discard etc.: pick the last option to keep the position's hand.
                    acts.last().unwrap().clone()
                });
            st.apply_unchecked(p, a);
            // Restore the hand if a draw added cards: keep only position cards plus draws (fine).
        }
        st.players[0].turns_taken = pos.turns;
        // Single-decision positions: the land drop is already made unless the position is about lands.
        if !pos.id.starts_with("land") {
            st.players[0].lands_played = st.players[0].land_plays_allowed;
        }
        let mut plan = crate::plan::generate(
            "bench",
            "bench",
            &defs,
            &[],
            &st.zones.library[0]
                .iter()
                .map(|&i| st.obj(i).def)
                .collect::<Vec<_>>(),
        );
        plan.tag_brain = tag_brain;
        let mut pilot = HeuristicPilot::new(plan);
        let acts = st.legal_actions();
        let view = st.view_for(0);
        let gdefs = st.defs.clone();
        let c = pilot.choose(&PilotContext {
            view: &view,
            defs: &gdefs,
            actions: &acts,
        });
        let a = &acts[c.index];
        let chose = match a {
            Action::Cast { card, .. } => format!("cast {}", st.name(*card)),
            Action::PlayLand { card, .. } => format!("play land {}", st.name(*card)),
            Action::Activate { source, .. } => format!("activate {}", st.name(*source)),
            other => format!("{other:?}"),
        };
        out.push(BenchResult {
            id: pos.id.into(),
            skill: pos.skill.into(),
            passed: (pos.check)(&st, a),
            chose,
            expected: pos.expected.into(),
        });
    }
    out
}
