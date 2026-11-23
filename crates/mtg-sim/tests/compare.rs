//! Statistical validation of the comparison procedure (spec 13.7) and of the anomaly detector.
use mtg_cards::deck::{import_text, ImportOptions, InputFormat};
use mtg_cards::{scryfall, CardDb};
use mtg_sim::decks::{load_deck, DefTable, UnsupportedPolicy};
use mtg_sim::goldfish::GoldfishScenario;
use mtg_sim::manifest::{Manifest, MANIFEST_SCHEMA};
use std::path::Path;

fn db() -> CardDb {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/cards-mini.json.gz");
    CardDb::from_snapshot(scryfall::load_snapshot(&p).unwrap())
}

fn deck_text() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/decks/urza-artifacts.txt"),
    )
    .unwrap()
}

fn manifest(db: &CardDb, text: &str, games: usize, seed: u64) -> Manifest {
    let (deck, _) = import_text(db, text, InputFormat::Auto, &ImportOptions::default()).unwrap();
    let mut t = DefTable::default();
    let l = load_deck(db, &deck, &mut t, UnsupportedPolicy::Stub).unwrap();
    let plan = mtg_sim::plan::generate(&deck.id, &deck.name, &t.defs, &l.commanders, &l.library);
    Manifest {
        schema: MANIFEST_SCHEMA,
        engine_version: "test".into(),
        compiler_version: "test".into(),
        script_set: "parser-v1".into(),
        tagger_version: "test".into(),
        pilot_version: "test".into(),
        data_snapshot: db.snapshot_id.clone(),
        scenario_kind: "goldfish".into(),
        scenario: GoldfishScenario {
            turn_limit: 16,
            ..Default::default()
        },
        games,
        master_seed: seed,
        policy: UnsupportedPolicy::Stub,
        deck,
        plan,
        metrics: vec![],
        align_library: None,
        seed_offset: 0,
        engine: "ours".into(),
    }
}

/// Identical decks: paired comparison gives exactly zero difference; with independent seeds the
/// false-positive rate of the kill-turn test must be near the nominal 5%.
#[test]
fn type_one_error_on_identical_decks() {
    let db = db();
    let text = deck_text();
    let m = manifest(&db, &text, 80, 1);
    let (c, _, _) = mtg_sim::compare::compare(&db, &m, &m, true, 80, 80, None).unwrap();
    assert_eq!(c.metrics[0].diff, 0.0);
    assert_eq!(c.metrics[0].label, "noise");
    let reps = 30;
    let mut false_pos = 0;
    for r in 0..reps {
        let m = manifest(&db, &text, 80, 100 + r);
        let (c, _, _) = mtg_sim::compare::compare(&db, &m, &m, false, 80, 80, None).unwrap();
        if c.metrics[0].label != "noise" {
            false_pos += 1;
        }
    }
    // Binomial(30, 0.05): P(X >= 6) is about 0.008.
    assert!(false_pos <= 5, "false positives {false_pos} of {reps}");
}

/// Known effect: replacing eight mana rocks with basic Islands must be detected as slower.
#[test]
fn detects_known_slowdown() {
    let db = db();
    let a = deck_text();
    let mut b = a.clone();
    for rock in [
        "Sol Ring (C21) 263",
        "Mind Stone",
        "Thought Vessel",
        "Fellwar Stone",
        "Worn Powerstone",
        "Thran Dynamo",
        "Gilded Lotus",
        "Grim Monolith",
    ] {
        let line = format!("1 {rock}\n");
        assert!(b.contains(&line), "{rock}");
        b = b.replacen(&line, "", 1);
    }
    b = b.replacen("27 Island", "35 Island", 1);
    let ma = manifest(&db, &a, 300, 7);
    let mb = manifest(&db, &b, 300, 7);
    let (c, _, _) = mtg_sim::compare::compare(&db, &ma, &mb, true, 300, 300, None).unwrap();
    let k = &c.metrics[0];
    assert!(k.ci_low > 0.0, "B (no rocks) should be slower: {k:?}");
    assert_eq!(k.label, "strong", "{k:?}");
    assert!(
        c.kill_turn_correlation > 0.3,
        "pairing should correlate games: {}",
        c.kill_turn_correlation
    );
}

/// Seeded bug: a card made uncastable must be flagged by the anomaly detector.
#[test]
fn anomaly_detector_catches_uncastable_card() {
    let db = db();
    let m = manifest(&db, &deck_text(), 200, 3);
    let (defs, loaded) = mtg_sim::manifest::prepare(&db, &m).unwrap();
    let mut defs = (*defs).clone();
    let i = defs
        .iter()
        .position(|d| d.name == "Thought Vessel")
        .unwrap();
    defs[i].faces[0].mana_cost = mtg_cards::ManaCost::parse("{40}").unwrap();
    let defs = std::sync::Arc::new(defs);
    let games: Vec<_> = (0..200)
        .map(|g| {
            let mut pilot = mtg_sim::heuristic::HeuristicPilot::new(m.plan.clone());
            mtg_sim::goldfish::play_game(
                g,
                m.game_seed(g),
                defs.clone(),
                &loaded.commanders,
                &loaded.library,
                &m.scenario,
                &mut pilot,
                false,
            )
        })
        .collect();
    let r = mtg_sim::metrics::aggregate(&games, vec![], m.scenario.turn_limit, 1);
    let lands = vec!["Island".to_string()];
    let a = mtg_sim::anomaly::detect(&r, &games, &lands, &[], &[], 120);
    assert!(
        a.iter()
            .any(|x| x.kind == "never_cast" && x.card.as_deref() == Some("Thought Vessel")),
        "{a:?}"
    );
    // The unmodified deck has no never-cast flag for it.
    let clean = mtg_sim::manifest::run(&db, &m, &[], None).unwrap();
    assert!(
        !clean
            .anomalies
            .iter()
            .any(|x| x.card.as_deref() == Some("Thought Vessel")),
        "{:?}",
        clean.anomalies
    );
}

/// Optimizer guards: never cuts interaction or stubs, only adds exact cards, keeps singleton.
#[test]
fn optimizer_respects_guards() {
    let db = db();
    let m = manifest(&db, &deck_text(), 60, 5);
    let c = mtg_sim::optimize::Constraints {
        max_swaps: 2,
        cuts_considered: 3,
        adds_per_cut: 2,
        screen_games: 40,
        validate_games: 60,
        ..Default::default()
    };
    let r = mtg_sim::optimize::optimize(&db, &m, &c).unwrap();
    let interaction = [
        "Counterspell",
        "Negate",
        "Swan Song",
        "Pongify",
        "Rapid Hybridization",
        "Cyclonic Rift",
    ];
    for (cut, _) in &r.cuts_considered {
        assert!(
            !interaction.contains(&cut.as_str()),
            "interaction card {cut} must not be cut"
        );
        let card = db.get(cut).unwrap();
        assert!(
            mtg_engine::behavior::compile(&card).tier <= mtg_engine::Tier::B,
            "{cut} is a stub and must not be judged"
        );
        assert!(!card.is_land(), "mana base is locked by default");
    }
    for s in &r.suggestions {
        let add = db.get(&s.swap_in[0]).unwrap();
        assert_eq!(
            mtg_engine::behavior::compile(&add).tier,
            mtg_engine::Tier::A,
            "{} added but not exact",
            add.name
        );
        assert!(add
            .color_identity
            .is_subset_of(mtg_cards::Colors::from_letters(&["U"])));
    }
    if let Some(cb) = &r.combined {
        let mut ins = cb.swap_in.clone();
        ins.sort();
        ins.dedup();
        assert_eq!(
            ins.len(),
            cb.swap_in.len(),
            "combined adds must be distinct"
        );
    }
}
