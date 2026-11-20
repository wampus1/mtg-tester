//! Show the Forge translation of one card: forge_one <snapshot> <index> <name>
use mtg_cards::{scryfall, CardDb};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let idx = mtg_sim::scripts::ForgeIndex::load(std::path::Path::new(&a[2])).unwrap();
    let c = db.resolve(&a[3]).unwrap().card;
    let t = &idx.cards[&c.faces[0].name];
    let d = mtg_engine::forge::translate(&c, t).unwrap();
    println!("tier {:?} notes {:?}", d.tier, d.notes);
    for f in &d.faces {
        for l in &f.lines {
            println!("  {:?}: {}", l.status, l.text);
        }
    }
    let (b, cc) = mtg_sim::scripts::best_def(&c, Some(&idx));
    println!("best: {} tier {:?} cross-check {:?}", b.script, b.tier, cc);
}
