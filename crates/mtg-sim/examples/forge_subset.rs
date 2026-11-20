//! Write a Forge index restricted to the cards of a snapshot: forge_subset <snapshot> <index> <out>
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let snap = mtg_cards::scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap();
    let idx = mtg_sim::scripts::ForgeIndex::load(std::path::Path::new(&a[2])).unwrap();
    let names: std::collections::BTreeSet<String> = snap
        .cards
        .iter()
        .flat_map(|c| [c.name.clone(), c.faces[0].name.clone()])
        .collect();
    let mut sub = idx.clone();
    sub.cards.retain(|k, _| names.contains(k));
    // Keep only token scripts referenced by the kept cards.
    let text: String = sub.cards.values().cloned().collect::<Vec<_>>().join("\n");
    sub.tokens.retain(|k, _| text.contains(k.as_str()));
    sub.save(std::path::Path::new(&a[3])).unwrap();
    println!(
        "{} card scripts, {} token scripts",
        sub.cards.len(),
        sub.tokens.len()
    );
}
