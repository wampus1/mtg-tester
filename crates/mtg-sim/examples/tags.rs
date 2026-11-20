//! Print the play tags of named cards: tags <snapshot> <card name>...
use mtg_cards::{scryfall, CardDb};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let forge = mtg_sim::scripts::default_forge();
    for name in &a[2..] {
        let Some(c) = db.get(name) else {
            println!("{name}: not found");
            continue;
        };
        let (d, _) = mtg_sim::scripts::best_def(&c, forge.as_deref());
        let t = mtg_sim::tagbrain::play_tags(&d);
        println!(
            "{} ({:?}): {}",
            c.name,
            d.tier,
            t.into_iter().collect::<Vec<_>>().join(" ")
        );
    }
}
