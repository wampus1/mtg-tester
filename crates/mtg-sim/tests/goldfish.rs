//! Goldfish pipeline: deterministic results and sane ranges on the fixture deck.
use mtg_cards::deck::{import_text, ImportOptions, InputFormat};
use mtg_cards::{scryfall, CardDb};
use mtg_sim::decks::{load_deck, DefTable, UnsupportedPolicy};
use mtg_sim::goldfish::GoldfishScenario;
use mtg_sim::manifest::{run, Manifest, MANIFEST_SCHEMA};
use std::path::Path;

fn manifest(db: &CardDb, games: usize) -> Manifest {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join("fixtures/decks/urza-artifacts.txt")).unwrap();
    let (deck, _) = import_text(db, &text, InputFormat::Auto, &ImportOptions::default()).unwrap();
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
        scenario: GoldfishScenario::default(),
        games,
        master_seed: 9,
        policy: UnsupportedPolicy::Stub,
        deck,
        plan,
        metrics: vec![],
        align_library: None,
        seed_offset: 0,
        engine: "ours".into(),
    }
}

#[test]
fn goldfish_is_reproducible_and_sane() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/cards-mini.json.gz");
    let db = CardDb::from_snapshot(scryfall::load_snapshot(&p).unwrap());
    let m = manifest(&db, 120);
    let a = run(&db, &m, &[], None).unwrap();
    let b = run(&db, &m, &[], None).unwrap();
    let ha: Vec<&String> = a.games.iter().map(|g| &g.final_hash).collect();
    let hb: Vec<&String> = b.games.iter().map(|g| &g.final_hash).collect();
    assert_eq!(
        ha, hb,
        "same manifest must give identical games regardless of thread scheduling"
    );
    assert!(a.results.crashed.is_empty());
    let r = &a.results;
    // Commander (4 mana) cast by turn 8 in most games; land drop on turn 1 nearly always.
    assert!(
        r.commander_cast_by_turn[7].value > 0.8,
        "{:?}",
        r.commander_cast_by_turn[7]
    );
    assert!(r.land_drop_by_turn[0].value > 0.9);
    // Mono-colored deck: color screw should be rare.
    assert!(r.color_screw.value < 0.1, "{:?}", r.color_screw);
    assert!(
        r.kill_by_turn[19].value > 0.5,
        "most games should kill passive opponents within 20 turns"
    );
}

#[test]
fn scripted_disruption_is_deterministic_and_consistent() {
    std::env::set_var("MTG_CHECK_INVARIANTS", "1");
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/cards-mini.json.gz");
    let db = CardDb::from_snapshot(scryfall::load_snapshot(&p).unwrap());
    let mut m = manifest(&db, 60);
    m.scenario.disruption = Some(mtg_sim::opponents::preset("high").unwrap().0);
    let a = run(&db, &m, &[], None).unwrap();
    let b = run(&db, &m, &[], None).unwrap();
    assert!(
        a.results.crashed.is_empty(),
        "crashes (invariant violations panic): {:?}",
        a.results.crashed
    );
    let ha: Vec<&String> = a.games.iter().map(|g| &g.final_hash).collect();
    let hb: Vec<&String> = b.games.iter().map(|g| &g.final_hash).collect();
    assert_eq!(ha, hb);
    assert!(
        a.games.iter().any(|g| g.commander_removed > 0),
        "commander should be removed in some games"
    );
    assert!(
        a.games
            .iter()
            .any(|g| g.disruption.iter().any(|(_, d)| d.starts_with("countered"))),
        "some spells should be countered"
    );
    assert!(
        a.games.iter().any(|g| g.outcome == "loss"),
        "the clock should win some games"
    );
}
