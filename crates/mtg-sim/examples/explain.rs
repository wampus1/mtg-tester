//! Explain how cards are translated: explain <snapshot> <index> <card name>...
//! Prints the Forge script, each line's status and the blocking reason.
use mtg_cards::{scryfall, CardDb};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let idx = mtg_sim::scripts::ForgeIndex::load(std::path::Path::new(&a[2])).unwrap();
    for name in &a[3..] {
        let Some(c) = db.get(name) else {
            println!("{name}: not found");
            continue;
        };
        let Some(t) = idx.cards.get(&c.faces[0].name) else {
            println!("{name}: no Forge script");
            continue;
        };
        let d = mtg_engine::forge::translate(&c, t);
        let reasons = mtg_engine::forge::LINE_REASONS.with(|r| r.borrow().clone());
        println!("== {} (tier {:?})", c.name, d.as_ref().map(|d| d.tier));
        let fc = mtg_engine::forge::parse_script(t);
        for (fi, f) in fc.faces.iter().enumerate() {
            for (li, (k, v)) in f.lines.iter().enumerate() {
                let why = reasons
                    .iter()
                    .find(|r| r.0 == fi && r.1 == li)
                    .map(|r| r.2.clone());
                let st = d
                    .as_ref()
                    .and_then(|d| d.faces.get(fi))
                    .and_then(|f| f.lines.get(li))
                    .map(|l| format!("{:?}", l.status))
                    .unwrap_or_default();
                println!(
                    "  [{}] {k}:{}",
                    why.unwrap_or(st),
                    v.chars().take(150).collect::<String>()
                );
            }
        }
    }
}
