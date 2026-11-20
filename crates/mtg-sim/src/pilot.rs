//! Pilot interface and built-in pilots.
use mtg_engine::behavior::CardDef;
use mtg_engine::view::InfoSetView;
use mtg_engine::Action;
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

pub struct PilotContext<'a> {
    pub view: &'a InfoSetView,
    pub defs: &'a [CardDef],
    pub actions: &'a [Action],
}

#[derive(Debug, Clone)]
pub struct Choice {
    pub index: usize,
    /// Short structured reason, recorded in the event log when enabled.
    pub reason: Option<String>,
}

pub trait Pilot: Send {
    fn name(&self) -> &'static str;
    fn version(&self) -> &'static str;
    fn choose(&mut self, ctx: &PilotContext) -> Choice;
    /// Choose with access to the full game state (for search pilots, which simulate ahead on
    /// determinized copies; hidden information is re-randomized before it is used).
    fn choose_in(&mut self, _st: &mtg_engine::GameState, ctx: &PilotContext) -> Choice {
        self.choose(ctx)
    }
}

/// Uniformly random legal actions. Used for fuzzing; never for reported results.
pub struct RandomPilot {
    rng: ChaCha8Rng,
}

impl RandomPilot {
    pub fn new(seed: u64) -> Self {
        RandomPilot {
            rng: ChaCha8Rng::seed_from_u64(seed),
        }
    }
}

impl Pilot for RandomPilot {
    fn name(&self) -> &'static str {
        "random"
    }
    fn version(&self) -> &'static str {
        "random-1"
    }
    fn choose(&mut self, ctx: &PilotContext) -> Choice {
        Choice {
            index: self.rng.gen_range(0..ctx.actions.len()),
            reason: None,
        }
    }
}
