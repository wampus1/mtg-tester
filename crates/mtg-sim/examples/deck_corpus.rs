//! Real-deck coverage: how many real Commander decks our engine plays end to end, and which
//! cards (and translation gaps) block the most decks.
//!   deck_corpus fetch [N]          download up to N public Commander decks from Archidekt
//!                                  (most viewed, then most recently updated) into
//!                                  .cache/deck-corpus/<id>.txt
//!   deck_corpus report [K]         decks fully playable (every card tier A/B), the cards that
//!                                  block the most decks, and the gaps behind them
//! Reads .cache/snapshot.json.gz and .cache/forge-index.json.gz.
use mtg_cards::{scryfall, CardDb};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const DIR: &str = ".cache/deck-corpus";

fn fetch(n: usize) {
    std::fs::create_dir_all(DIR).unwrap();
    let agent = scryfall::net::agent();
    let mut ids: Vec<u64> = vec![];
    for order in ["-viewCount", "-updatedAt"] {
        let mut page = 1;
        while ids.len() < n && page <= 20 {
            let url = format!(
                "https://archidekt.com/api/decks/v3/?deckFormat=3&orderBy={order}&page={page}"
            );
            let Ok(r) = agent
                .get(&url)
                .set("User-Agent", scryfall::net::USER_AGENT)
                .call()
            else {
                break;
            };
            let v: serde_json::Value = r.into_json().unwrap_or_default();
            let res = v["results"].as_array().cloned().unwrap_or_default();
            if res.is_empty() {
                break;
            }
            for d in res {
                if let Some(id) = d["id"].as_u64() {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
            page += 1;
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        if ids.len() >= n {
            break;
        }
    }
    ids.truncate(n);
    let mut got = 0;
    for id in ids {
        let p = Path::new(DIR).join(format!("{id}.txt"));
        if p.exists() {
            got += 1;
            continue;
        }
        match mtg_cards::deck::fetch_deck_url(&format!("https://archidekt.com/decks/{id}")) {
            Ok((_name, text)) => {
                std::fs::write(&p, text).unwrap();
                got += 1;
            }
            Err(e) => eprintln!("deck {id}: {e}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    println!("{got} decks in {DIR}");
}

fn report(k: usize) {
    let db = CardDb::from_snapshot(
        scryfall::load_snapshot(Path::new(".cache/snapshot.json.gz")).unwrap(),
    );
    mtg_sim::scripts::install_subtypes(&db);
    let idx = mtg_sim::scripts::ForgeIndex::load(Path::new(".cache/forge-index.json.gz")).unwrap();
    // Per card name: blocked? and its blocking reasons.
    let mut verdict: BTreeMap<String, Option<Vec<String>>> = BTreeMap::new();
    let mut card_reasons = |c: &mtg_cards::Card| -> Option<Vec<String>> {
        if let Some(v) = verdict.get(&c.name) {
            return v.clone();
        }
        let r = match idx.cards.get(&c.faces[0].name) {
            None => Some(vec!["no Forge script".to_string()]),
            Some(t) => match mtg_engine::forge::translate(c, t) {
                None => Some(vec!["not translated".to_string()]),
                Some(def) if matches!(def.tier, mtg_engine::Tier::A | mtg_engine::Tier::B) => None,
                Some(_) => {
                    let rs: Vec<(usize, usize, String)> =
                        mtg_engine::forge::LINE_REASONS.with(|r| r.borrow().clone());
                    let mut v: Vec<String> =
                        rs.into_iter().map(|x| x.2.trim().to_string()).collect();
                    v.sort();
                    v.dedup();
                    if v.is_empty() {
                        v.push("stub".into());
                    }
                    Some(v)
                }
            },
        };
        verdict.insert(c.name.clone(), r.clone());
        r
    };
    let mut decks: Vec<(String, Vec<String>)> = vec![]; // (deck, blocking cards)
    let mut reasons_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut files: Vec<_> = std::fs::read_dir(DIR)
        .expect("no corpus: run `deck_corpus fetch` first")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    files.sort();
    for p in files {
        let text = std::fs::read_to_string(&p).unwrap();
        let Ok((deck, _)) = mtg_cards::deck::import_text(
            &db,
            &text,
            mtg_cards::deck::InputFormat::Auto,
            &Default::default(),
        ) else {
            continue;
        };
        if deck.commanders.is_empty() {
            continue;
        }
        let mut blocked = BTreeSet::new();
        for e in deck.commanders.iter().chain(deck.mainboard.iter()) {
            let Some(c) = db.resolve(&e.name).map(|r| r.card) else {
                continue;
            };
            if c.is_basic_land() {
                continue;
            }
            if let Some(rs) = card_reasons(&c) {
                blocked.insert(c.name.clone());
                reasons_of.insert(c.name.clone(), rs);
            }
        }
        decks.push((
            p.file_stem().unwrap().to_string_lossy().to_string(),
            blocked.into_iter().collect(),
        ));
    }
    let n = decks.len();
    let full = decks.iter().filter(|d| d.1.is_empty()).count();
    println!(
        "{n} decks; fully playable in our engine: {full} ({:.1}%)",
        100.0 * full as f64 / n.max(1) as f64
    );
    let mut counts: Vec<usize> = decks.iter().map(|d| d.1.len()).collect();
    counts.sort();
    let bucket = |lo: usize, hi: usize| counts.iter().filter(|&&c| c >= lo && c <= hi).count();
    println!(
        "blocking cards per deck: median {}, 0: {}, 1-5: {}, 6-10: {}, 11-20: {}, 21-30: {}, 31+: {}",
        counts.get(n / 2).copied().unwrap_or(0),
        bucket(0, 0),
        bucket(1, 5),
        bucket(6, 10),
        bucket(11, 20),
        bucket(21, 30),
        bucket(31, usize::MAX)
    );
    // Cards by decks they block, and by decks they alone block.
    let mut by_card: BTreeMap<&String, (usize, usize)> = BTreeMap::new();
    for d in &decks {
        for c in &d.1 {
            let e = by_card.entry(c).or_default();
            e.0 += 1;
            if d.1.len() == 1 {
                e.1 += 1;
            }
        }
    }
    let mut v: Vec<_> = by_card.into_iter().collect();
    v.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
    println!("cards blocking the most decks (decks, decks blocked by it alone): reasons");
    for (c, (m, sole)) in v.iter().take(k) {
        println!(
            "{m:>4} {sole:>3} {c}: {}",
            reasons_of[*c]
                .join(" | ")
                .chars()
                .take(150)
                .collect::<String>()
        );
    }
    // Greedy: cards to fix, in the order that makes the most decks fully playable.
    let mut left: Vec<BTreeSet<String>> = decks
        .iter()
        .map(|d| d.1.iter().cloned().collect())
        .collect();
    let mut done = full;
    println!("greedy order (fix this card -> decks fully playable):");
    for step in 1..=k {
        let mut score: BTreeMap<&String, usize> = BTreeMap::new();
        for d in &left {
            if d.len() == 1 {
                *score.entry(d.iter().next().unwrap()).or_default() += 1;
            }
        }
        // Fall back to the most frequent card when no single card finishes a deck.
        let best = score
            .iter()
            .max_by_key(|x| *x.1)
            .map(|x| (*x.0).clone())
            .or_else(|| {
                let mut f: BTreeMap<&String, usize> = BTreeMap::new();
                for d in &left {
                    for c in d {
                        *f.entry(c).or_default() += 1;
                    }
                }
                f.into_iter().max_by_key(|x| x.1).map(|x| x.0.clone())
            });
        let Some(best) = best else { break };
        for d in left.iter_mut() {
            d.remove(&best);
        }
        let now = left.iter().filter(|d| d.is_empty()).count();
        if step <= 15 || step % 10 == 0 {
            println!("{step:>4}. {best} -> {now} decks (+{})", now - done);
        }
        done = now;
    }
    // Reasons by decks they touch.
    let mut by_reason: BTreeMap<&String, BTreeSet<usize>> = BTreeMap::new();
    for (i, d) in decks.iter().enumerate() {
        for c in &d.1 {
            for r in &reasons_of[c] {
                by_reason.entry(r).or_default().insert(i);
            }
        }
    }
    let mut rv: Vec<_> = by_reason.into_iter().map(|(r, s)| (s.len(), r)).collect();
    rv.sort_by(|a, b| b.0.cmp(&a.0));
    println!("gaps by decks they appear in:");
    for (m, r) in rv.iter().take(k) {
        println!("{m:>4} {r}");
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(|s| s.as_str()) {
        Some("fetch") => fetch(a.get(2).and_then(|s| s.parse().ok()).unwrap_or(300)),
        Some("report") => report(a.get(2).and_then(|s| s.parse().ok()).unwrap_or(40)),
        _ => eprintln!("usage: deck_corpus fetch [N] | report [K]"),
    }
}
