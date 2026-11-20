//! Build the Forge index (if needed) and measure coverage + parser/Forge agreement over the pool.
//! Usage: forge_coverage <snapshot> <forge res dir or index.json.gz> [commit]
use mtg_cards::{scryfall, CardDb};
use mtg_sim::scripts::{best_def, CrossCheck, ForgeIndex};
use std::collections::BTreeMap;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let src = std::path::Path::new(&a[2]);
    let idx = if src.is_dir() {
        let i =
            ForgeIndex::from_dir(src, a.get(3).map(|s| s.as_str()).unwrap_or("unknown")).unwrap();
        i.install_tokens();
        i
    } else {
        ForgeIndex::load(src).unwrap()
    };
    let mut tiers: BTreeMap<String, usize> = BTreeMap::new();
    let mut weighted: BTreeMap<String, f64> = BTreeMap::new();
    let mut checks: BTreeMap<String, usize> = BTreeMap::new();
    let mut disagree = vec![];
    let mut wsum = 0.0;
    let legal: Vec<_> = db
        .cards()
        .iter()
        .filter(|c| c.commander_legality == mtg_cards::model::Legality::Legal)
        .collect();
    for c in &legal {
        let (d, cc) = best_def(c, Some(&idx));
        let k = format!("{:?}", d.tier);
        *tiers.entry(k.clone()).or_default() += 1;
        let w = c
            .edhrec_rank
            .map(|r| 1.0 / (r as f64 + 50.0))
            .unwrap_or(0.0);
        *weighted.entry(k).or_default() += w;
        wsum += w;
        let ck = match &cc {
            CrossCheck::Disagree(x) => {
                disagree.push(format!("{}: {x}", c.name));
                "disagree".to_string()
            }
            other => format!("{other:?}"),
        };
        *checks.entry(ck).or_default() += 1;
    }
    println!(
        "{} commander-legal cards, Forge index {} cards",
        legal.len(),
        idx.cards.len()
    );
    for (k, v) in &tiers {
        println!(
            "  tier {k}: {v} ({:.1}%), {:.1}% popularity-weighted",
            100.0 * *v as f64 / legal.len() as f64,
            100.0 * weighted[k] / wsum
        );
    }
    println!("cross-check: {checks:?}");
    for d in disagree.iter().take(25) {
        println!("  {}", &d[..d.len().min(260)]);
    }
    if src.is_dir() {
        idx.save(std::path::Path::new(".cache/forge-index.json.gz"))
            .unwrap();
    }
}
