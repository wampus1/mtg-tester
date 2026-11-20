//! Card Data Service.
pub mod color;
pub mod db;
pub mod deck;
pub mod mana_cost;
pub mod model;
pub mod scryfall;
pub mod tags;
pub mod typeline;
pub mod validate;

pub use color::{Color, Colors};
pub use db::CardDb;
pub use deck::{Deck, DeckEntry};
pub use mana_cost::{ManaCost, ManaSymbol};
pub use model::{Card, Face, Layout, Snapshot};
pub use typeline::{CardType, Supertype, TypeLine};

/// Default data directory: `$MTG_TESTER_DATA` or `./.cache`.
pub fn data_dir() -> std::path::PathBuf {
    std::env::var_os("MTG_TESTER_DATA")
        .map(Into::into)
        .unwrap_or_else(|| std::path::PathBuf::from(".cache"))
}

pub fn default_snapshot_path() -> std::path::PathBuf {
    data_dir().join("snapshot.json.gz")
}
