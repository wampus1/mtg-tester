//! Coverage work planner (compact output).
//!   gap_brief rank [N]            top reasons by cards they alone block, and top reason pairs
//!   gap_brief show <reason> [K]   samples (Oracle text + Forge line), param frequencies, and the
//!                                 params the Forge Java effect class reads
//!   gap_brief whatif <r1> <r2>..  cards fully unlocked if all these reasons were solved
//! Reads .cache/snapshot.json.gz and .cache/forge-index.json.gz.
use mtg_cards::{scryfall, CardDb};
use std::collections::{BTreeMap, BTreeSet};

struct Row {
    name: String,
    oracle: String,
    weight: f64,
    reasons: Vec<(String, String)>, // (reason, raw line)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let cmd = a.get(1).map(|s| s.as_str()).unwrap_or("rank");
    let db = CardDb::from_snapshot(
        scryfall::load_snapshot(std::path::Path::new(".cache/snapshot.json.gz")).unwrap(),
    );
    mtg_sim::scripts::install_subtypes(&db);
    let idx =
        mtg_sim::scripts::ForgeIndex::load(std::path::Path::new(".cache/forge-index.json.gz"))
            .unwrap();
    let mut rows = vec![];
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
        if rs.is_empty() {
            continue;
        }
        let fc = mtg_engine::forge::parse_script(t);
        let reasons = rs
            .iter()
            .map(|(fi, li, why)| {
                let raw = fc
                    .faces
                    .get(*fi)
                    .and_then(|f| f.lines.get(*li))
                    .map(|l| format!("{}:{}", l.0, l.1))
                    .unwrap_or_default();
                (why.trim().to_string(), raw)
            })
            .collect();
        rows.push(Row {
            name: c.name.clone(),
            oracle: c.all_text().replace('\n', " / "),
            weight: c
                .edhrec_rank
                .map(|r| 1.0 / (r as f64 + 50.0))
                .unwrap_or(0.0),
            reasons,
        });
    }
    let distinct =
        |r: &Row| -> BTreeSet<String> { r.reasons.iter().map(|x| x.0.clone()).collect() };
    match cmd {
        "rank" => {
            let n: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(40);
            let mut sole: BTreeMap<String, (usize, f64)> = BTreeMap::new();
            let mut pairs: BTreeMap<(String, String), usize> = BTreeMap::new();
            for r in &rows {
                let d: Vec<String> = distinct(r).into_iter().collect();
                if d.len() == 1 {
                    let e = sole.entry(d[0].clone()).or_default();
                    e.0 += 1;
                    e.1 += r.weight;
                } else if d.len() == 2 {
                    *pairs.entry((d[0].clone(), d[1].clone())).or_default() += 1;
                }
            }
            let mut v: Vec<_> = sole.into_iter().collect();
            v.sort_by(|x, y| y.1 .0.cmp(&x.1 .0));
            println!(
                "blocked cards: {}; sole-blocker reasons (cards, weight):",
                rows.len()
            );
            for (k, (c, w)) in v.iter().take(n) {
                println!("{c:>4} {w:.3} {k}");
            }
            let mut p: Vec<_> = pairs.into_iter().collect();
            p.sort_by(|x, y| y.1.cmp(&x.1));
            println!("top reason pairs (cards blocked by exactly these two):");
            for ((x, y), c) in p.iter().take(n / 2) {
                println!("{c:>4} {x} + {y}");
            }
        }
        "show" => {
            let want = a.get(2).cloned().unwrap_or_default();
            let k: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(8);
            let mut hit: Vec<&Row> = rows
                .iter()
                .filter(|r| r.reasons.iter().any(|x| x.0 == want))
                .collect();
            let sole = hit.iter().filter(|r| distinct(r).len() == 1).count();
            hit.sort_by(|x, y| y.weight.partial_cmp(&x.weight).unwrap());
            println!("{} cards ({} sole)", hit.len(), sole);
            let mut params: BTreeMap<String, usize> = BTreeMap::new();
            let mut apis: BTreeMap<String, usize> = BTreeMap::new();
            for r in &hit {
                for (why, raw) in &r.reasons {
                    if *why != want {
                        continue;
                    }
                    for part in raw.split('|') {
                        if let Some((key, val)) = part.trim().split_once('$') {
                            let key = key.trim_start_matches(|c| c != ':').trim_start_matches(':');
                            let key = if key.is_empty() {
                                part.trim().split('$').next().unwrap()
                            } else {
                                key
                            };
                            *params.entry(key.trim().to_string()).or_default() += 1;
                            if ["AB", "SP", "DB"].iter().any(|p| key.trim().ends_with(p)) {
                                *apis.entry(val.trim().to_string()).or_default() += 1;
                            }
                        }
                    }
                }
            }
            for r in hit.iter().filter(|r| distinct(r).len() == 1).take(k) {
                let raw = &r.reasons.iter().find(|x| x.0 == want).unwrap().1;
                println!(
                    "- {} | {}",
                    r.name,
                    r.oracle.chars().take(150).collect::<String>()
                );
                println!("    {}", raw.chars().take(220).collect::<String>());
            }
            let mut pv: Vec<_> = params.into_iter().collect();
            pv.sort_by(|x, y| y.1.cmp(&x.1));
            println!(
                "params: {}",
                pv.iter()
                    .take(25)
                    .map(|(k, v)| format!("{k}:{v}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            // The Java effect class's parameters (the spec).
            let api = want
                .strip_prefix("api ")
                .map(|s| s.to_string())
                .or_else(|| apis.iter().max_by_key(|x| x.1).map(|x| x.0.clone()));
            if let Some(api) = api {
                let p = format!(
                    ".cache/forge/repo/forge-game/src/main/java/forge/game/ability/effects/{api}Effect.java"
                );
                if let Ok(src) = std::fs::read_to_string(&p) {
                    let mut ps: BTreeSet<String> = BTreeSet::new();
                    for cap in src.split("Param(\"").skip(1) {
                        if let Some(end) = cap.find('"') {
                            ps.insert(cap[..end].to_string());
                        }
                    }
                    println!(
                        "{api}Effect.java params: {}",
                        ps.into_iter().collect::<Vec<_>>().join(" ")
                    );
                }
            }
            // Where Ironsmith implements it (its Rust source is the porting reference).
            let iron =
                std::env::var("MTG_IRONSMITH_HOME").unwrap_or_else(|_| "../ironsmith".into());
            let key: String = want
                .trim_start_matches("api ")
                .trim_start_matches("keyword ")
                .trim_start_matches("trigger ")
                .trim_start_matches("param ")
                .chars()
                .flat_map(|c| {
                    if c.is_uppercase() {
                        vec!['_', c.to_ascii_lowercase()]
                    } else if c == ' ' {
                        vec!['_']
                    } else {
                        vec![c]
                    }
                })
                .collect::<String>()
                .trim_start_matches('_')
                .to_string();
            if !key.is_empty() {
                let out = std::process::Command::new("sh")
                    .arg("-c")
                    .arg(format!(
                        "cd {iron}/crates 2>/dev/null && (find . -path '*/src/*' -name '*{key}*.rs' | grep -v test | head -8; grep -rlI --include=*.rs -i '{}' ironsmith-engine/src 2>/dev/null | grep -v test | head -5) | sort -u",
                        key.replace('_', "")
                    ))
                    .output();
                if let Ok(o) = out {
                    let t = String::from_utf8_lossy(&o.stdout);
                    if !t.trim().is_empty() {
                        println!("Ironsmith ({iron}/crates):");
                        for l in t.lines().take(12) {
                            println!("  {l}");
                        }
                    }
                }
            }
        }
        "curve" => {
            // Greedy: repeatedly solve the reason that unlocks the most cards; print the curve.
            let mut solved: BTreeSet<String> = BTreeSet::new();
            let mut left: Vec<BTreeSet<String>> = rows.iter().map(distinct).collect();
            let total = left.len();
            let mut done = 0usize;
            let steps: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(400);
            let mut all: BTreeMap<String, usize> = BTreeMap::new();
            for d in &left {
                for r in d {
                    *all.entry(r.clone()).or_default() += 1;
                }
            }
            println!("blocked {total}, distinct reasons {}", all.len());
            for step in 1..=steps {
                // Score each reason by the cards it would finish (remaining set size 1),
                // falling back to frequency.
                let mut fin: BTreeMap<&String, usize> = BTreeMap::new();
                for d in &left {
                    if d.len() == 1 {
                        *fin.entry(d.iter().next().unwrap()).or_default() += 1;
                    }
                }
                let Some((best, n)) = fin
                    .iter()
                    .max_by_key(|x| *x.1)
                    .map(|(k, v)| ((*k).clone(), *v))
                else {
                    break;
                };
                solved.insert(best.clone());
                for d in left.iter_mut() {
                    d.remove(&best);
                }
                let before = done;
                done = left.iter().filter(|d| d.is_empty()).count();
                let _ = n;
                if step % 25 == 0 || step <= 10 {
                    println!("{step:>4} reasons -> {done:>5} cards ({:+})", done - before);
                }
            }
        }
        "whatif" => {
            let set: BTreeSet<String> = a[2..].iter().cloned().collect();
            let (mut n, mut w) = (0, 0.0);
            for r in &rows {
                if distinct(r).is_subset(&set) {
                    n += 1;
                    w += r.weight;
                }
            }
            println!("{n} cards unlocked (weight {w:.3})");
        }
        _ => eprintln!("usage: gap_brief rank [N] | show <reason> [K] | whatif <r1> <r2>..."),
    }
}
