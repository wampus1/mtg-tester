//! Deterministic Commander rules engine.
//!
//! Stable API (see docs/engine-api.md):
//! - [`GameState::new`] — `new_game(config, decks, seeds)`
//! - [`GameState::legal_actions`] — legal actions for the pending decision
//! - [`GameState::apply`] — apply an action and run to the next decision
//! - [`GameState::view_for`] — information-set view for one player
//! - [`GameState::snapshot`] / [`GameState::restore`] / [`GameState::state_hash`]
//! - [`GameState::explain`] — why an object has its characteristics
pub mod actions;
pub mod behavior;
pub mod combat;
pub mod daynight;
pub mod effects;
pub mod events;
pub mod forge;
pub mod game;
pub mod invariants;
pub mod kwext;
pub mod layers;
pub mod mana;
pub mod parser;
pub mod rng;
pub mod sba;
pub mod script;
pub mod state;
pub mod testkit;
pub mod view;

pub use actions::Action;
pub use behavior::{CardDef, Tier};
pub use state::*;
