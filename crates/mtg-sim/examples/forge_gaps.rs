//! Most common reasons Forge lines fail to translate, weighted by card popularity, counting
//! cards for which that reason is the only blocker. forge_gaps <snapshot> <index> [samples]
use mtg_cards::{scryfall, CardDb};
use std::collections::BTreeMap;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let idx = mtg_sim::scripts::ForgeIndex::load(std::path::Path::new(&a[2])).unwrap();
    let show = a.get(3).and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
    // Samples only from cards at least this popular (MINW=0 shows any card).
    let minw: f64 = std::env::var("MINW")
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(0.001);
    let mut reasons: BTreeMap<String, (usize, f64, usize, Vec<String>)> = BTreeMap::new();
    let mut hist: BTreeMap<usize, usize> = BTreeMap::new();
    for c in db
        .cards()
        .iter()
        .filter(|c| c.commander_legality == mtg_cards::model::Legality::Legal)
    {
        let Some(t) = idx.cards.get(&c.faces[0].name) else {
            continue;
        };
        if mtg_engine::forge::translate(c, t).is_none() {
            continue;
        }
        let rs: Vec<(usize, usize, String)> =
            mtg_engine::forge::LINE_REASONS.with(|r| r.borrow().clone());
        let w = c
            .edhrec_rank
            .map(|r| 1.0 / (r as f64 + 50.0))
            .unwrap_or(0.0);
        let fc = mtg_engine::forge::parse_script(t);
        let mut distinct: Vec<String> = rs.iter().map(|x| x.2.clone()).collect();
        distinct.sort();
        distinct.dedup();
        for (fi, li, why) in &rs {
            let e = reasons.entry(why.clone()).or_default();
            e.0 += 1;
            e.1 += w;
            if e.3.len() < show && w >= minw {
                let raw = fc
                    .faces
                    .get(*fi)
                    .and_then(|f| f.lines.get(*li))
                    .map(|l| l.1.chars().take(180).collect::<String>())
                    .unwrap_or_default();
                e.3.push(format!("{}: {raw}", c.name));
            }
        }
        *hist.entry(distinct.len().min(6)).or_insert(0usize) += 1;
        if distinct.len() == 1 {
            reasons.get_mut(&distinct[0]).unwrap().2 += 1;
        }
    }
    let mut v: Vec<_> = reasons.into_iter().collect();
    v.sort_by(|a, b| b.1 .1.partial_cmp(&a.1 .1).unwrap());
    println!(
        "cards by number of distinct blocking reasons (0 = fully translated, 6 = 6+): {hist:?}"
    );
    println!("lines  weight  sole-blocker-cards  reason");
    let top: usize = std::env::var("TOP")
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(60);
    for (k, (n, w, sole, ex)) in v.iter().take(top) {
        println!("{n:>6} {w:>7.3} {sole:>6}  {k}");
        for e in ex {
            println!("          {e}");
        }
    }
}
