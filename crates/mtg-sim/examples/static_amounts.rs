//! Cards whose static P/T bonus uses an amount other than a fixed number, a count of matching
//! permanents or counters on the card (these evaluated to 0 before the static_amount fix).
use mtg_cards::{scryfall, CardDb};
fn main() {
    let db = CardDb::from_snapshot(
        scryfall::load_snapshot(std::path::Path::new(".cache/snapshot.json.gz")).unwrap(),
    );
    mtg_sim::scripts::install_subtypes(&db);
    let idx =
        mtg_sim::scripts::ForgeIndex::load(std::path::Path::new(".cache/forge-index.json.gz"))
            .unwrap();
    let mut hits = vec![];
    for c in db
        .cards()
        .iter()
        .filter(|c| c.commander_legality == mtg_cards::model::Legality::Legal)
    {
        let Some(t) = idx.cards.get(&c.faces[0].name) else {
            continue;
        };
        let Some(def) = mtg_engine::forge::translate(c, t) else {
            continue;
        };
        if !matches!(def.tier, mtg_engine::Tier::A | mtg_engine::Tier::B) {
            continue;
        }
        use mtg_engine::behavior::StaticDef;
        use mtg_engine::script::Amount;
        fn simple(a: &Amount) -> bool {
            matches!(
                a,
                Amount::N(_) | Amount::Count(_) | Amount::CountersOnSelf(_)
            )
        }
        fn bad(st: &StaticDef) -> Option<String> {
            match st {
                StaticDef::Buff {
                    power, toughness, ..
                } if !simple(power) || !simple(toughness) => Some(
                    format!("{power:?} / {toughness:?}")
                        .chars()
                        .take(70)
                        .collect(),
                ),
                StaticDef::Conditional { inner, .. } => bad(inner),
                _ => None,
            }
        }
        if let Some(why) = def
            .faces
            .iter()
            .flat_map(|f| f.statics.iter())
            .find_map(bad)
        {
            hits.push((c.edhrec_rank.unwrap_or(u32::MAX), c.name.clone(), why));
        }
    }
    hits.sort();
    println!("{} tier A/B cards", hits.len());
    for h in hits.iter().take(25) {
        println!("{:>6} {} ({})", h.0, h.1, h.2);
    }
}
