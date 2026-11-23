//! Paired A/B of pilot settings on a deck: tag brain off (A) vs on (B).
//! pilot_ab <snapshot> <games> <deck>...  [env PRESET=mid for disruption]
use mtg_cards::deck::{import_text, ImportOptions, InputFormat};
use mtg_cards::{scryfall, CardDb};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let games: usize = a[2].parse().unwrap();
    let forge = mtg_sim::scripts::default_forge();
    for f in &a[3..] {
        let (deck, _) = import_text(
            &db,
            &std::fs::read_to_string(f).unwrap(),
            InputFormat::Auto,
            &ImportOptions::default(),
        )
        .unwrap();
        let mut t = mtg_sim::decks::DefTable::with_forge(forge.clone());
        let l =
            mtg_sim::decks::load_deck(&db, &deck, &mut t, mtg_sim::decks::UnsupportedPolicy::Stub)
                .unwrap();
        let plan =
            mtg_sim::plan::generate(&deck.id, &deck.name, &t.defs, &l.commanders, &l.library);
        let mut m = mtg_sim::manifest::Manifest {
            schema: 1,
            engine_version: "x".into(),
            compiler_version: "x".into(),
            script_set: mtg_sim::scripts::script_set_id(forge.as_deref()),
            tagger_version: "x".into(),
            pilot_version: "x".into(),
            data_snapshot: db.snapshot_id.clone(),
            scenario_kind: "goldfish".into(),
            scenario: Default::default(),
            games,
            master_seed: 77,
            policy: mtg_sim::decks::UnsupportedPolicy::Stub,
            deck,
            plan,
            metrics: vec![],
            align_library: None,
            seed_offset: 0,
            engine: "ours".into(),
        };
        if let Ok(p) = std::env::var("PRESET") {
            m.scenario.disruption = Some(mtg_sim::opponents::preset(&p).unwrap().0);
        }
        let mut off = m.clone();
        match std::env::var("AB").as_deref() {
            Ok("phase") => off.plan.phase_weight = 0.0,
            Ok("learned") => off.plan.use_learned = false,
            Ok("ranker") => off.plan.use_ranker = false,
            Ok("search") => m.plan.search.enabled = true,
            Ok("tune") => {
                let mut t2 = mtg_sim::decks::DefTable::with_forge(forge.clone());
                let l2 = mtg_sim::decks::load_deck(
                    &db,
                    &m.deck,
                    &mut t2,
                    mtg_sim::decks::UnsupportedPolicy::Stub,
                )
                .unwrap();
                let (r, msg) = mtg_sim::search::tune_ranker(
                    t2.freeze(),
                    &l2.commanders,
                    &l2.library,
                    &m.plan,
                    60,
                    4242,
                );
                eprintln!("{msg}");
                m.plan.ranker = r;
            }
            Ok("all") => {
                off.plan.tag_brain = false;
                off.plan.phase_weight = 0.0;
            }
            _ => off.plan.tag_brain = false,
        }
        let (c, _, _) = mtg_sim::compare::compare(&db, &off, &m, true, games, games, None).unwrap();
        let k = &c.metrics[0];
        println!(
            "{:<40} kill turn off {:.2} on {:.2}  diff {:+.2} ({:+.2} to {:+.2}) {}",
            f.rsplit('/').next().unwrap(),
            k.mean_a,
            k.mean_b,
            k.diff,
            k.ci_low,
            k.ci_high,
            k.label
        );
    }
}
