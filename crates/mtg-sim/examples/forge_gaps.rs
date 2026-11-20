//! Most common Forge constructs the translator leaves inert, weighted by card popularity.
use mtg_cards::{scryfall, CardDb};
use mtg_engine::behavior::LineStatus;
use std::collections::BTreeMap;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let idx = mtg_sim::scripts::ForgeIndex::load(std::path::Path::new(&a[2])).unwrap();
    let mut gaps: BTreeMap<String, (usize, f64)> = BTreeMap::new();
    let mut blocking: BTreeMap<String, usize> = BTreeMap::new();
    let mut samples: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in db.cards().iter().filter(|c| c.commander_legality == mtg_cards::model::Legality::Legal) {
        let Some(t) = idx.cards.get(&c.faces[0].name) else { continue };
        let fc = mtg_engine::forge::parse_script(t);
        let Some(d) = mtg_engine::forge::translate(c, t) else { continue };
        let w = c.edhrec_rank.map(|r| 1.0 / (r as f64 + 50.0)).unwrap_or(0.0);
        let mut inert = vec![];
        for (fi, f) in d.faces.iter().enumerate() {
            let Some(ff) = fc.faces.get(fi) else { continue };
            for (li, l) in f.lines.iter().enumerate() {
                if l.status == LineStatus::Unparsed {
                    let key = ff.lines.get(li).map(|(k, v)| {
                        let head = v.split(" | ").next().unwrap_or("");
                        let api = head.split_whitespace().last().unwrap_or("");
                        match k.as_str() {
                            "K" => format!("K:{}", v.split(':').next().unwrap_or("")),
                            "T" => format!("T:{}", v.split(" | ").next().unwrap_or("")),
                            "S" => format!("S:{}", v.split(" | ").next().unwrap_or("")),
                            _ => format!("{k}:{api}"),
                        }
                    }).unwrap_or_else(|| "P/T".into());
                    inert.push(key.clone());
                    let sm = samples.entry(key.clone()).or_default();
                    if sm.len() < 6 && w > 0.0005 {
                        let raw = ff.lines.get(li).map(|x| x.1.clone()).unwrap_or_default();
                        let sub = raw.split(" | ").filter_map(|p| p.strip_prefix("Execute$ ").or(p.strip_prefix("SubAbility$ "))).next().and_then(|n| ff.svars.get(n)).cloned().unwrap_or_default();
                        sm.push(format!("{}: {} || {}", c.name, raw.chars().take(200).collect::<String>(), sub.chars().take(160).collect::<String>()));
                    }
                    let e = gaps.entry(key).or_default();
                    e.0 += 1;
                    e.1 += w;
                }
            }
        }
        if inert.len() == 1 {
            *blocking.entry(inert[0].clone()).or_default() += 1;
        }
    }
    let mut v: Vec<_> = gaps.into_iter().collect();
    v.sort_by(|a, b| b.1 .1.partial_cmp(&a.1 .1).unwrap());
    println!("inert Forge constructs (count, popularity weight):");
    for (k, (n, w)) in v.iter().take(40) {
        println!("  {n:>6} {w:>8.3}  {k}  (sole blocker for {} cards)", blocking.get(k).unwrap_or(&0));
        if std::env::var("SAMPLES").is_ok() {
            for x in samples.get(k).into_iter().flatten() {
                println!("        {x}");
            }
        }
    }
}
