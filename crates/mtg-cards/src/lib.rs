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

/// Folder that holds the program in a packaged release (the folder of the executable), if this
/// is a packaged release: it has a `data` folder next to the executable.
pub fn release_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    dir.join("data").is_dir().then_some(dir)
}

/// Default data directory: `$MTG_TESTER_DATA`, else `./.cache` in a source checkout, else the
/// `data` folder next to the executable (packaged release), else `./.cache`.
pub fn data_dir() -> std::path::PathBuf {
    if let Some(d) = std::env::var_os("MTG_TESTER_DATA") {
        return d.into();
    }
    let local = std::path::PathBuf::from(".cache");
    if local.is_dir() {
        return local;
    }
    match release_dir() {
        Some(r) => r.join("data"),
        None => local,
    }
}

/// Default folder for run results: `./runs` in a source checkout, `runs` next to the executable
/// in a packaged release.
pub fn runs_dir() -> std::path::PathBuf {
    if std::path::Path::new(".cache").is_dir() || std::path::Path::new("Cargo.toml").is_file() {
        return std::path::PathBuf::from("runs");
    }
    match release_dir() {
        Some(r) => r.join("runs"),
        None => std::path::PathBuf::from("runs"),
    }
}

pub fn default_snapshot_path() -> std::path::PathBuf {
    data_dir().join("snapshot.json.gz")
}
