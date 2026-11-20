//! Tier coverage of the N most popular commander-legal cards (EDHREC rank): top_coverage <snapshot> <index> [N...]
use mtg_cards::{scryfall, CardDb};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let idx = mtg_sim::scripts::ForgeIndex::load(std::path::Path::new(&a[2])).unwrap();
    let mut cards: Vec<_> = db
        .cards()
        .iter()
        .filter(|c| {
            c.commander_legality == mtg_cards::model::Legality::Legal
                && c.edhrec_rank.is_some()
                && !c.is_basic_land()
        })
        .collect();
    cards.sort_by_key(|c| c.edhrec_rank.unwrap());
    let tiers: Vec<mtg_engine::Tier> = cards
        .iter()
        .take(5000)
        .map(|c| mtg_sim::scripts::best_def(c, Some(&idx)).0.tier)
        .collect();
    for n in [100usize, 500, 1000, 2000, 5000] {
        let t = &tiers[..n.min(tiers.len())];
        let ab = t.iter().filter(|x| **x <= mtg_engine::Tier::B).count();
        let a_ = t.iter().filter(|x| **x == mtg_engine::Tier::A).count();
        println!(
            "top {n:>5}: tier A {:>5.1}%, A or B {:>5.1}%",
            100.0 * a_ as f64 / t.len() as f64,
            100.0 * ab as f64 / t.len() as f64
        );
    }
    if a.len() > 3 {
        let n: usize = a[3].parse().unwrap();
        println!("\nNot exact among the top {n}:");
        for (c, t) in cards.iter().zip(&tiers).take(n) {
            if *t > mtg_engine::Tier::B {
                let why = match idx.cards.get(&c.faces[0].name) {
                    Some(text) => {
                        let _ = mtg_engine::forge::translate(c, text);
                        let fc = mtg_engine::forge::parse_script(text);
                        mtg_engine::forge::LINE_REASONS.with(|r| {
                            r.borrow()
                                .iter()
                                .map(|(fi, li, w)| {
                                    format!(
                                        "{w} [{}]",
                                        fc.faces
                                            .get(*fi)
                                            .and_then(|f| f.lines.get(*li))
                                            .map(|l| l.1.chars().take(110).collect::<String>())
                                            .unwrap_or_default()
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join(" | ")
                        })
                    }
                    None => "no Forge script".into(),
                };
                println!("  {} (rank {}): {}", c.name, c.edhrec_rank.unwrap(), why);
            }
        }
    }
}
