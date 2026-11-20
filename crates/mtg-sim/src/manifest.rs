//! Experiment manifests and the run orchestrator (spec 9).
use crate::decks::{load_deck, DefTable, UnsupportedPolicy};
use crate::fidelity::{deck_report, FidelityReport};
use crate::goldfish::{play_game, GameSummary, GoldfishScenario};
use crate::heuristic::HeuristicPilot;
use crate::metrics::{aggregate, GoldfishResults};
use crate::plan::PlanProfile;
use mtg_cards::{CardDb, Deck};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub const MANIFEST_SCHEMA: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub schema: u32,
    pub engine_version: String,
    pub compiler_version: String,
    /// Card script set: parser version, or parser + Forge translator @ Forge commit.
    #[serde(default = "default_script_set")]
    pub script_set: String,
    pub tagger_version: String,
    pub pilot_version: String,
    pub data_snapshot: String,
    pub scenario_kind: String,
    pub scenario: GoldfishScenario,
    pub games: usize,
    pub master_seed: u64,
    pub policy: UnsupportedPolicy,
    /// The resolved deck, embedded so the run is reproducible without the original file.
    pub deck: Deck,
    pub plan: PlanProfile,
    pub metrics: Vec<String>,
}

fn default_script_set() -> String {
    "parser-v1".into()
}

impl Manifest {
    pub fn game_seed(&self, i: usize) -> u64 {
        mtg_engine::rng::derive_seed(self.master_seed, &format!("game/{i}"))
    }
}

pub struct RunOutput {
    pub results: GoldfishResults,
    pub fidelity: FidelityReport,
    pub games: Vec<GameSummary>,
    pub elapsed_secs: f64,
}

/// Build definitions and the loaded deck for a manifest.
pub fn prepare(db: &CardDb, m: &Manifest) -> anyhow::Result<(std::sync::Arc<Vec<mtg_engine::CardDef>>, crate::decks::LoadedDeck)> {
    if db.snapshot_id != m.data_snapshot {
        anyhow::bail!("manifest needs card data snapshot {} but {} is loaded. Next step: load the matching snapshot from .cache/snapshots/{}.json.gz with --snapshot.", m.data_snapshot, db.snapshot_id, m.data_snapshot);
    }
    let forge = if m.script_set.contains("forge") { crate::scripts::default_forge() } else { None };
    let have = crate::scripts::script_set_id(forge.as_deref());
    if have != m.script_set {
        anyhow::bail!("manifest needs card script set {} but {} is available. Next step: import the matching Forge scripts with `mtg scripts import-forge`.", m.script_set, have);
    }
    let mut table = DefTable::with_forge(forge);
    let loaded = load_deck(db, &m.deck, &mut table, m.policy)?;
    Ok((table.freeze(), loaded))
}

pub fn run(db: &CardDb, m: &Manifest, keep_events_for: &[usize], progress: Option<&(dyn Fn(usize) + Sync)>) -> anyhow::Result<RunOutput> {
    let (defs, loaded) = prepare(db, m)?;
    let t0 = std::time::Instant::now();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let outs: Vec<Result<GameSummary, u64>> = (0..m.games)
        .into_par_iter()
        .map(|i| {
            let seed = m.game_seed(i);
            let mut pilot = HeuristicPilot::new(m.plan.clone());
            let defs = defs.clone();
            let keep = keep_events_for.contains(&i);
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| play_game(i, seed, defs, &loaded.commanders, &loaded.library, &m.scenario, &mut pilot, keep)));
            let d = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if let Some(p) = progress {
                p(d);
            }
            r.map_err(|_| seed)
        })
        .collect();
    let mut games = vec![];
    let mut crashed = vec![];
    for o in outs {
        match o {
            Ok(g) => games.push(g),
            Err(seed) => crashed.push(seed),
        }
    }
    let results = aggregate(&games, crashed, m.scenario.turn_limit, m.master_seed);
    // Fidelity, weighted by plays in these games.
    let mut counts: std::collections::BTreeMap<u32, u32> = Default::default();
    for &c in &loaded.library {
        *counts.entry(c).or_default() += 1;
    }
    let mut cards: Vec<(&mtg_engine::CardDef, u32, bool)> = loaded.commanders.iter().map(|&c| (&defs[c as usize], 1, true)).collect();
    for (c, n) in &counts {
        cards.push((&defs[*c as usize], *n, false));
    }
    let mut fidelity = deck_report(&cards, None, &loaded.removed, &format!("{:?}", m.policy).to_lowercase());
    fidelity.compiler = m.script_set.clone();
    // Play weighting from game summaries.
    let mut plays_by_tier: std::collections::BTreeMap<String, u32> = Default::default();
    let mut total = 0u32;
    for g in &games {
        for (name, k) in &g.plays_by_card {
            if let Some(d) = defs.iter().find(|d| &d.name == name || d.faces.iter().any(|f| &f.name == name)) {
                *plays_by_tier.entry(format!("{:?}", d.tier)).or_default() += k;
                total += k;
            }
        }
    }
    fidelity.play_weighted_by_tier = Some(plays_by_tier.into_iter().map(|(k, v)| (k, 100.0 * v as f64 / total.max(1) as f64)).collect());
    for f in fidelity.flagged_cards.iter_mut() {
        let k = games.iter().filter(|g| g.plays_by_card.contains_key(&f.name) || defs.iter().any(|d| d.name == f.name && d.faces.iter().any(|fc| g.plays_by_card.contains_key(&fc.name)))).count();
        f.play_rate = Some(k as f64 / games.len().max(1) as f64);
    }
    Ok(RunOutput { results, fidelity, games, elapsed_secs: t0.elapsed().as_secs_f64() })
}
