//! Turn resolved decks into engine definitions, apply the unsupported-card policy, and build
//! random legal decks for fuzzing.
use mtg_cards::{Card, CardDb, Deck, DeckEntry};
use mtg_engine::behavior::{compile, CardDef, Tier};
use mtg_engine::DefIdx;
use rand::seq::SliceRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Policy for cards the engine cannot run exactly (spec 5.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnsupportedPolicy {
    /// Refuse to run if any card is Tier C or X, or any line is unresolved.
    Strict,
    /// Play Tier C cards as stubs and flag the run (default). Unresolved lines are removed and flagged.
    Stub,
}

/// Shared definition table for one game or batch.
#[derive(Default, Clone)]
pub struct DefTable {
    pub defs: Vec<CardDef>,
    by_oracle: BTreeMap<String, DefIdx>,
    overrides: BTreeMap<String, CardDef>,
    forge: Option<std::sync::Arc<crate::scripts::ForgeIndex>>,
}

impl DefTable {
    pub fn with_overrides(overrides: Vec<CardDef>) -> DefTable {
        let mut t = DefTable::default();
        for o in overrides {
            t.overrides.insert(o.oracle_id.clone(), o);
        }
        t
    }
    /// Use translated Forge scripts where they reach a better tier than the parser.
    pub fn with_forge(forge: Option<std::sync::Arc<crate::scripts::ForgeIndex>>) -> DefTable {
        DefTable {
            forge,
            ..Default::default()
        }
    }
    pub fn add(&mut self, card: &Card) -> DefIdx {
        if let Some(&i) = self.by_oracle.get(&card.oracle_id) {
            return i;
        }
        let d = match self.overrides.get(&card.oracle_id) {
            Some(o) => o.clone(),
            None if self.forge.is_some() => crate::scripts::best_def(card, self.forge.as_deref()).0,
            None => compile(card),
        };
        let i = self.defs.len() as DefIdx;
        self.by_oracle.insert(card.oracle_id.clone(), i);
        self.defs.push(d);
        i
    }
    pub fn freeze(&self) -> Arc<Vec<CardDef>> {
        Arc::new(self.defs.clone())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedDeck {
    pub name: String,
    pub deck_id: String,
    pub commanders: Vec<DefIdx>,
    pub library: Vec<DefIdx>,
    /// Unresolved names removed under the stub policy.
    pub removed: Vec<String>,
}

pub fn load_deck(
    db: &CardDb,
    deck: &Deck,
    table: &mut DefTable,
    policy: UnsupportedPolicy,
) -> anyhow::Result<LoadedDeck> {
    let mut commanders = vec![];
    for e in &deck.commanders {
        let c = db
            .by_oracle_id(&e.oracle_id)
            .ok_or_else(|| anyhow::anyhow!("commander {} not in card data", e.name))?;
        commanders.push(table.add(&c));
    }
    let mut library = vec![];
    for e in &deck.mainboard {
        let c = db
            .by_oracle_id(&e.oracle_id)
            .ok_or_else(|| anyhow::anyhow!("card {} not in card data", e.name))?;
        let i = table.add(&c);
        for _ in 0..e.qty {
            library.push(i);
        }
    }
    let removed: Vec<String> = deck.unresolved.iter().map(|u| u.raw_name.clone()).collect();
    if policy == UnsupportedPolicy::Strict {
        if !removed.is_empty() {
            anyhow::bail!("strict policy: unresolved cards {}. Next step: fix the names or use --policy stub.", removed.join(", "));
        }
        let bad: Vec<String> = commanders
            .iter()
            .chain(&library)
            .map(|&i| &table.defs[i as usize])
            .filter(|d| d.tier >= Tier::C)
            .map(|d| format!("{} (tier {:?})", d.name, d.tier))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        if !bad.is_empty() {
            anyhow::bail!("strict policy: {} card(s) are not implemented exactly: {}. Next step: use --policy stub, or add manual scripts.", bad.len(), bad.join(", "));
        }
    }
    Ok(LoadedDeck {
        name: deck.name.clone(),
        deck_id: deck.id.clone(),
        commanders,
        library,
        removed,
    })
}

/// Build a random (roughly) legal Commander deck from a card pool: random commander, 36-40
/// basic lands of its colors, the rest random cards within its color identity.
pub fn random_deck(db: &CardDb, rng: &mut impl Rng) -> Deck {
    let cards = db.cards();
    let legal: Vec<&Arc<Card>> = cards
        .iter()
        .filter(|c| c.commander_legality == mtg_cards::model::Legality::Legal)
        .collect();
    let commanders: Vec<&&Arc<Card>> = legal
        .iter()
        .filter(|c| c.commander.can_be_commander)
        .collect();
    let cmd = commanders.choose(rng).expect("pool has a commander");
    let ci = cmd.color_identity;
    let mut pool: Vec<&&Arc<Card>> = legal
        .iter()
        .filter(|c| {
            c.color_identity.is_subset_of(ci) && !c.is_basic_land() && c.oracle_id != cmd.oracle_id
        })
        .collect();
    pool.shuffle(rng);
    let n_lands = rng.gen_range(34..=40);
    let n_spells = (99 - n_lands).min(pool.len());
    let mut main: Vec<mtg_cards::DeckEntry> = pool
        .iter()
        .take(n_spells)
        .map(|c| mtg_cards::DeckEntry {
            name: c.name.clone(),
            oracle_id: c.oracle_id.clone(),
            qty: 1,
            tags: vec![],
        })
        .collect();
    let basics: Vec<&Arc<Card>> = cards
        .iter()
        .filter(|c| c.is_basic_land() && !c.type_line().has_super(mtg_cards::Supertype::Snow))
        .collect();
    let mut colors: Vec<mtg_cards::Color> = ci.iter().collect();
    if colors.is_empty() {
        colors = vec![];
    }
    let remaining = 99 - main.len();
    for i in 0..remaining {
        let basic = if colors.is_empty() {
            basics
                .iter()
                .find(|b| b.name == "Wastes")
                .or(basics.first())
        } else {
            let c = colors[i % colors.len()];
            basics.iter().find(|b| b.name == c.basic_land_type())
        };
        if let Some(b) = basic {
            if let Some(e) = main.iter_mut().find(|e| e.oracle_id == b.oracle_id) {
                e.qty += 1;
            } else {
                main.push(mtg_cards::DeckEntry {
                    name: b.name.clone(),
                    oracle_id: b.oracle_id.clone(),
                    qty: 1,
                    tags: vec![],
                });
            }
        }
    }
    let mut d = Deck {
        id: String::new(),
        name: format!("random {}", cmd.name),
        format: "commander".into(),
        commanders: vec![mtg_cards::DeckEntry {
            name: cmd.name.clone(),
            oracle_id: cmd.oracle_id.clone(),
            qty: 1,
            tags: vec![],
        }],
        companion: None,
        mainboard: main,
        sideboard: vec![],
        maybeboard: vec![],
        unresolved: vec![],
        source: "random".into(),
        version: 1,
        notes: String::new(),
    };
    d.id = d.content_id();
    d
}

/// Reorder a library so cards in `reference` (oracle ids, with repeats) take the same positions;
/// cards not in the reference fill the remaining positions in a stable order.
pub fn align_library(lib: &[DefIdx], defs: &[CardDef], reference: &[String]) -> Vec<DefIdx> {
    let mut pool: Vec<DefIdx> = lib.to_vec();
    pool.sort_by(|a, b| {
        defs[*a as usize]
            .oracle_id
            .cmp(&defs[*b as usize].oracle_id)
    });
    let mut out: Vec<Option<DefIdx>> = vec![None; reference.len().max(lib.len())];
    for (pos, oid) in reference.iter().enumerate() {
        if let Some(i) = pool
            .iter()
            .position(|d| &defs[*d as usize].oracle_id == oid)
        {
            out[pos] = Some(pool.remove(i));
        }
    }
    let mut rest = pool.into_iter();
    for slot in out.iter_mut() {
        if slot.is_none() {
            *slot = rest.next();
        }
    }
    out.into_iter().flatten().chain(rest).collect()
}

/// Canonical library reference order for a deck: oracle ids sorted, with repeats.
pub fn library_reference(deck: &Deck) -> Vec<String> {
    let mut v = vec![];
    for e in &deck.mainboard {
        for _ in 0..e.qty {
            v.push(e.oracle_id.clone());
        }
    }
    v.sort();
    v
}

/// Deterministic reference deck for a commander, built from popular cards (EDHREC rank) in its
/// color identity by a role template: 36 lands, 10 ramp, 10 draw, 8 removal, 2 sweepers, rest
/// creatures/other. Used for gauntlets; not an optimized list.
pub fn reference_deck(db: &CardDb, commander: &str) -> anyhow::Result<Deck> {
    let cmd = db
        .resolve(commander)
        .ok_or_else(|| anyhow::anyhow!("no card named {commander}"))?
        .card;
    if !cmd.commander.can_be_commander {
        anyhow::bail!("{} cannot be a commander", cmd.name);
    }
    let ci = cmd.color_identity;
    let mut pool: Vec<&Arc<Card>> = db
        .cards()
        .iter()
        .filter(|c| {
            c.commander_legality == mtg_cards::model::Legality::Legal
                && c.color_identity.is_subset_of(ci)
                && c.oracle_id != cmd.oracle_id
                && !c.is_basic_land()
                && !c.game_changer
                && c.edhrec_rank.is_some()
        })
        .collect();
    pool.sort_by_key(|c| (c.edhrec_rank.unwrap(), c.name.clone()));
    let tags = |c: &Card| mtg_cards::tags::derive_tags(c);
    let mut chosen: Vec<Arc<Card>> = vec![];
    let take = |pred: &dyn Fn(&Card) -> bool, n: usize, chosen: &mut Vec<Arc<Card>>| {
        let mut k = 0;
        for c in &pool {
            if k >= n {
                break;
            }
            if !chosen.iter().any(|x| x.oracle_id == c.oracle_id) && pred(c) {
                chosen.push((*c).clone());
                k += 1;
            }
        }
    };
    let nonland = |c: &Card| !c.is_land();
    let in_ci = |m: &String| {
        m == "C" || mtg_cards::Colors::from_letters(std::slice::from_ref(m)).is_subset_of(ci)
    };
    take(
        &|c| {
            c.is_land()
                && c.produced_mana.iter().all(in_ci)
                && c.produced_mana.iter().any(|m| m != "C")
        },
        if ci.count() <= 1 { 6 } else { 14 },
        &mut chosen,
    );
    take(&|c| nonland(c) && tags(c).contains("ramp"), 10, &mut chosen);
    take(
        &|c| nonland(c) && tags(c).contains("draw") && !tags(c).contains("ramp"),
        10,
        &mut chosen,
    );
    take(
        &|c| nonland(c) && tags(c).contains("removal"),
        8,
        &mut chosen,
    );
    take(
        &|c| nonland(c) && tags(c).contains("sweeper"),
        2,
        &mut chosen,
    );
    take(
        &|c| nonland(c) && c.is_type(mtg_cards::CardType::Creature),
        99usize.saturating_sub(chosen.len() + 36 - if ci.count() <= 1 { 6 } else { 14 }),
        &mut chosen,
    );
    let mut main: Vec<DeckEntry> = chosen
        .iter()
        .map(|c| DeckEntry {
            name: c.name.clone(),
            oracle_id: c.oracle_id.clone(),
            qty: 1,
            tags: vec![],
        })
        .collect();
    let basics: Vec<&Arc<Card>> = db
        .cards()
        .iter()
        .filter(|c| c.is_basic_land() && !c.type_line().has_super(mtg_cards::Supertype::Snow))
        .collect();
    let colors: Vec<mtg_cards::Color> = ci.iter().collect();
    let mut i = 0;
    while main.iter().map(|e| e.qty).sum::<u32>() < 99 {
        let b = if colors.is_empty() {
            basics.iter().find(|b| b.name == "Wastes")
        } else {
            basics
                .iter()
                .find(|b| b.name == colors[i % colors.len()].basic_land_type())
        };
        let b = b.ok_or_else(|| anyhow::anyhow!("basic land missing from card data"))?;
        match main.iter_mut().find(|e| e.oracle_id == b.oracle_id) {
            Some(e) => e.qty += 1,
            None => main.push(DeckEntry {
                name: b.name.clone(),
                oracle_id: b.oracle_id.clone(),
                qty: 1,
                tags: vec![],
            }),
        }
        i += 1;
    }
    let mut d = Deck {
        id: String::new(),
        name: format!("reference {}", cmd.name),
        format: "commander".into(),
        commanders: vec![DeckEntry {
            name: cmd.name.clone(),
            oracle_id: cmd.oracle_id.clone(),
            qty: 1,
            tags: vec![],
        }],
        companion: None,
        mainboard: main,
        sideboard: vec![],
        maybeboard: vec![],
        unresolved: vec![],
        source: "reference-deck generator v1".into(),
        version: 1,
        notes: "Generated from popularity and role tags; not an optimized list.".into(),
    };
    d.id = d.content_id();
    Ok(d)
}
