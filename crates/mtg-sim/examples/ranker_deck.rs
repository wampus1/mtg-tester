//! Does a deck-specific ranker generalize to new games of the same deck?
//! ranker_deck <snapshot> <train_games> <test_games> <deck>...
use mtg_cards::deck::{import_text, ImportOptions, InputFormat};
use mtg_cards::{scryfall, CardDb};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let (ntr, nte): (usize, usize) = (a[2].parse().unwrap(), a[3].parse().unwrap());
    let forge = mtg_sim::scripts::default_forge();
    for f in &a[4..] {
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
        let defs = t.freeze();
        let tr = mtg_sim::search::collect_samples(
            defs.clone(),
            &l.commanders,
            &l.library,
            &plan,
            ntr,
            11,
        );
        let te = mtg_sim::search::collect_samples(
            defs.clone(),
            &l.commanders,
            &l.library,
            &plan,
            nte,
            99,
        );
        let (z, _, _) = mtg_sim::ranker::evaluate(&Default::default(), &te);
        println!(
            "{}: {} train / {} test samples, zero baseline mse {z:.3}",
            f.rsplit('/').next().unwrap(),
            tr.len(),
            te.len()
        );
        for l2 in [0.2, 1.0, 3.0] {
            for ep in [3usize, 6, 12] {
                let w = mtg_sim::ranker::train(&tr, ep, 0.05, l2);
                let (m, acc, n) = mtg_sim::ranker::evaluate(&w, &te);
                println!(
                    "   l2 {l2} epochs {ep}: test mse {m:.3}, sign accuracy {:.1}% ({n} clear)",
                    acc * 100.0
                );
            }
        }
    }
}
