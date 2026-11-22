//! Cards blocked by a given translation-failure reason (substring match), most popular first.
//! reason_cards <snapshot> <index> <reason-substring> [limit]. SOLE=1: only sole blockers.
use mtg_cards::{scryfall, CardDb};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let idx = mtg_sim::scripts::ForgeIndex::load(std::path::Path::new(&a[2])).unwrap();
    let pat = a[3].clone();
    let limit: usize = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(40);
    let sole_only = std::env::var("SOLE").is_ok();
    let mut out = vec![];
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
        let mut distinct: Vec<String> = rs.iter().map(|x| x.2.clone()).collect();
        distinct.sort();
        distinct.dedup();
        let Some(hit) = rs.iter().find(|x| x.2.contains(&pat)) else {
            continue;
        };
        let sole = distinct.len() == 1;
        if sole_only && !sole {
            continue;
        }
        let rank = c.edhrec_rank.unwrap_or(999_999);
        out.push((
            rank,
            c.name.clone(),
            sole,
            hit.2.clone(),
            distinct.join(" ; "),
        ));
    }
    out.sort();
    println!("{} cards", out.len());
    for (rank, name, sole, why, all) in out.into_iter().take(limit) {
        println!(
            "{rank:>6} {name} [{}] {why} || {all}",
            if sole { "sole" } else { "+" }
        );
    }
}
