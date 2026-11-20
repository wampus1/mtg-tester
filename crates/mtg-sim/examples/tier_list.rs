//! List commander-legal cards of a given tier with their notes: `tier_list <snapshot> <A|B|C|X> [limit]`.
use mtg_cards::{scryfall, CardDb};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    let want = a[2].as_str();
    let limit: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(20);
    let mut notes: std::collections::BTreeMap<String, usize> = Default::default();
    let mut shown = 0;
    for c in db
        .cards()
        .iter()
        .filter(|c| c.commander_legality == mtg_cards::model::Legality::Legal)
    {
        let d = mtg_engine::behavior::compile(c);
        if format!("{:?}", d.tier) == want {
            for n in &d.notes {
                *notes.entry(n.chars().take(100).collect()).or_default() += 1;
            }
            if shown < limit {
                println!("{}: {}", d.name, d.notes.join("; "));
                shown += 1;
            }
        }
    }
    let mut v: Vec<_> = notes.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    for (n, k) in v.into_iter().take(10) {
        println!("{k:>6}  {n}");
    }
}
