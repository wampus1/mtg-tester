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
    /// Library order reference (oracle ids). Paired comparisons align both decks' libraries to
    /// the same reference so that unchanged cards keep their positions and the same seed shuffles
    /// them to the same places (common random numbers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align_library: Option<Vec<String>>,
    /// Offset added to game indexes when deriving seeds (used for independent-seed controls).
    #[serde(default)]
    pub seed_offset: u64,
    /// Which engine plays the games: "ours", "forge", or "auto" (Forge when the deck has cards
    /// our engine can't fully play and Forge is installed).
    #[serde(default = "default_engine")]
    pub engine: String,
}

fn default_engine() -> String {
    "ours".into()
}

fn default_script_set() -> String {
    "parser-v1".into()
}

impl Manifest {
    pub fn game_seed(&self, i: usize) -> u64 {
        mtg_engine::rng::derive_seed(
            self.master_seed,
            &format!("game/{}", i as u64 + self.seed_offset),
        )
    }
}

pub struct RunOutput {
    pub anomalies: Vec<crate::anomaly::Anomaly>,
    pub results: GoldfishResults,
    pub fidelity: FidelityReport,
    pub games: Vec<GameSummary>,
    pub elapsed_secs: f64,
}

/// Build definitions and the loaded deck for a manifest.
pub fn prepare(
    db: &CardDb,
    m: &Manifest,
) -> anyhow::Result<(
    std::sync::Arc<Vec<mtg_engine::CardDef>>,
    crate::decks::LoadedDeck,
)> {
    if db.snapshot_id != m.data_snapshot {
        anyhow::bail!("manifest needs card data snapshot {} but {} is loaded. Next step: load the matching snapshot from .cache/snapshots/{}.json.gz with --snapshot.", m.data_snapshot, db.snapshot_id, m.data_snapshot);
    }
    if m.pilot_version.contains("+kb:") && m.pilot_version != crate::heuristic::pilot_version() {
        anyhow::bail!("manifest was run with pilot {} but {} is loaded (knowledge base or learned weights changed). Next step: restore the matching data/play-knowledge.json and learned-tag-weights.json.", m.pilot_version, crate::heuristic::pilot_version());
    }
    let forge = if m.script_set.contains("forge") {
        crate::scripts::default_forge()
    } else {
        None
    };
    let have = crate::scripts::script_set_id(forge.as_deref());
    if have != m.script_set {
        anyhow::bail!("manifest needs card script set {} but {} is available. Next step: import the matching Forge scripts with `mtg scripts import-forge`.", m.script_set, have);
    }
    let mut table = DefTable::with_forge(forge);
    let mut loaded = load_deck(db, &m.deck, &mut table, m.policy)?;
    if let Some(order) = &m.align_library {
        loaded.library = crate::decks::align_library(&loaded.library, &table.defs, order);
    }
    Ok((table.freeze(), loaded))
}

/// Play the games in Forge (see `forge_backend`) or Ironsmith (`ironsmith_backend`).
fn run_external(
    engine: &str,
    m: &Manifest,
    defs: &std::sync::Arc<Vec<mtg_engine::CardDef>>,
    loaded: &crate::decks::LoadedDeck,
    unsupported: &[String],
    progress: Option<&(dyn Fn(usize) + Sync)>,
) -> anyhow::Result<RunOutput> {
    if m.scenario.disruption.is_some() {
        anyhow::bail!("scripted opponents are only available in our engine; run without --preset");
    }
    let commanders: Vec<String> = m.deck.commanders.iter().map(|e| e.name.clone()).collect();
    let main: Vec<(String, u32)> = m
        .deck
        .mainboard
        .iter()
        .map(|e| (e.name.clone(), e.qty))
        .collect();
    // Each Forge process is a JVM with a 2 GB heap; MTG_FORGE_JOBS overrides the count.
    let jobs = std::env::var("MTG_FORGE_JOBS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2)
                .min(8)
        });
    // External engines are slow (Forge: a few games per minute per core); "auto" caps the run.
    let games = if m.engine == "auto" {
        m.games.min(300)
    } else {
        m.games
    };
    let fr = if engine == "forge" {
        let forge = crate::forge_backend::locate().ok_or_else(|| {
            anyhow::anyhow!("Forge is not installed. Next step: build it with `mvn -DskipTests -Dcheckstyle.skip -pl forge-gui-desktop -am package` in .cache/forge/repo (or set MTG_FORGE_HOME).")
        })?;
        crate::forge_backend::run(
            &forge,
            "Deck",
            &commanders,
            &main,
            m.scenario.opponents,
            games,
            m.master_seed,
            m.scenario.turn_limit,
            jobs,
            m.scenario.opponent_life,
        )?
    } else {
        let inst = crate::ironsmith_backend::locate().ok_or_else(|| {
            anyhow::anyhow!("Ironsmith is not installed. Next step: in an Ironsmith checkout at ../ironsmith (or MTG_IRONSMITH_HOME), build the card registry and `cargo build --release -p ironsmith-tools --bin goldfish`.")
        })?;
        let r = crate::ironsmith_backend::run(
            &inst,
            &commanders,
            &main,
            m.scenario.opponents,
            games,
            m.master_seed,
            m.scenario.turn_limit,
            jobs,
        )?;
        crate::forge_backend::ForgeRun {
            games: r.games,
            stopped: 0,
            elapsed_secs: r.elapsed_secs,
            stderr_tail: String::new(),
        }
    };
    if let Some(p) = progress {
        p(m.games);
    }
    if fr.games.is_empty() {
        anyhow::bail!(
            "{engine} played no games. Its last output:\n{}",
            fr.stderr_tail
        );
    }
    let results = aggregate(&fr.games, vec![], m.scenario.turn_limit, m.master_seed);
    let mut counts: std::collections::BTreeMap<u32, u32> = Default::default();
    for &c in &loaded.library {
        *counts.entry(c).or_default() += 1;
    }
    let mut cards: Vec<(&mtg_engine::CardDef, u32, bool)> = loaded
        .commanders
        .iter()
        .map(|&c| (&defs[c as usize], 1, true))
        .collect();
    for (c, n) in &counts {
        cards.push((&defs[*c as usize], *n, false));
    }
    let mut fidelity = deck_report(
        &cards,
        None,
        &loaded.removed,
        &format!("{:?}", m.policy).to_lowercase(),
    );
    fidelity.compiler = m.script_set.clone();
    fidelity.engine = engine.into();
    fidelity.engine_note = format!(
        "{} of {} games completed{}{}; {}",
        fr.games.len(),
        games,
        if games < m.games {
            format!(
                " (capped from {} for speed; use --engine forge for all)",
                m.games
            )
        } else {
            String::new()
        },
        if fr.stopped > 0 {
            format!(", {} stopped by Forge's clock and left out", fr.stopped)
        } else {
            String::new()
        },
        if unsupported.is_empty() {
            format!("requested with --engine {engine}")
        } else {
            format!(
                "our engine can't fully play {} card(s): {}",
                unsupported.len(),
                unsupported
                    .iter()
                    .take(8)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    );
    Ok(RunOutput {
        anomalies: vec![],
        results,
        fidelity,
        games: fr.games,
        elapsed_secs: fr.elapsed_secs,
    })
}

pub fn run(
    db: &CardDb,
    m: &Manifest,
    keep_events_for: &[usize],
    progress: Option<&(dyn Fn(usize) + Sync)>,
) -> anyhow::Result<RunOutput> {
    let (defs, loaded) = prepare(db, m)?;
    let unsupported: Vec<String> = loaded
        .commanders
        .iter()
        .chain(loaded.library.iter())
        .map(|&c| &defs[c as usize])
        .filter(|d| matches!(d.tier, mtg_engine::Tier::C | mtg_engine::Tier::X))
        .map(|d| d.name.clone())
        .chain(loaded.removed.iter().cloned())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let external = match m.engine.as_str() {
        "forge" => Some("forge"),
        "ironsmith" => Some("ironsmith"),
        // Ironsmith only on request (--engine ironsmith).
        "auto" if !unsupported.is_empty() && crate::forge_backend::available() => Some("forge"),
        _ => None,
    };
    if let Some(engine) = external {
        return run_external(engine, m, &defs, &loaded, &unsupported, progress);
    }
    let t0 = std::time::Instant::now();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let outs: Vec<Result<GameSummary, u64>> = (0..m.games)
        .into_par_iter()
        .map(|i| {
            let seed = m.game_seed(i);
            let mut pilot: Box<dyn crate::pilot::Pilot> = if m.plan.search.enabled {
                Box::new(crate::search::SearchPilot::new(
                    m.plan.clone(),
                    seed,
                    m.scenario.turn_limit,
                ))
            } else {
                Box::new(HeuristicPilot::new(m.plan.clone()))
            };
            let defs = defs.clone();
            let keep = keep_events_for.contains(&i);
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                play_game(
                    i,
                    seed,
                    defs,
                    &loaded.commanders,
                    &loaded.library,
                    &m.scenario,
                    pilot.as_mut(),
                    keep,
                )
            }));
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
    let mut cards: Vec<(&mtg_engine::CardDef, u32, bool)> = loaded
        .commanders
        .iter()
        .map(|&c| (&defs[c as usize], 1, true))
        .collect();
    for (c, n) in &counts {
        cards.push((&defs[*c as usize], *n, false));
    }
    let mut fidelity = deck_report(
        &cards,
        None,
        &loaded.removed,
        &format!("{:?}", m.policy).to_lowercase(),
    );
    fidelity.compiler = m.script_set.clone();
    if m.engine == "auto" && !unsupported.is_empty() {
        fidelity.engine_note = format!(
            "{} card(s) our engine can't fully play ran as stubs because Forge is not installed; install it (see README, \"Install with the Forge engine\") and auto mode runs this deck in Forge",
            unsupported.len()
        );
    }
    // Play weighting from game summaries.
    let mut plays_by_tier: std::collections::BTreeMap<String, u32> = Default::default();
    let mut total = 0u32;
    for g in &games {
        for (name, k) in &g.plays_by_card {
            if let Some(d) = defs
                .iter()
                .find(|d| &d.name == name || d.faces.iter().any(|f| &f.name == name))
            {
                *plays_by_tier.entry(format!("{:?}", d.tier)).or_default() += k;
                total += k;
            }
        }
    }
    fidelity.play_weighted_by_tier = Some(
        plays_by_tier
            .into_iter()
            .map(|(k, v)| (k, 100.0 * v as f64 / total.max(1) as f64))
            .collect(),
    );
    for f in fidelity.flagged_cards.iter_mut() {
        let k = games
            .iter()
            .filter(|g| {
                g.plays_by_card.contains_key(&f.name)
                    || defs.iter().any(|d| {
                        d.name == f.name
                            && d.faces
                                .iter()
                                .any(|fc| g.plays_by_card.contains_key(&fc.name))
                    })
            })
            .count();
        f.play_rate = Some(k as f64 / games.len().max(1) as f64);
    }
    let lands: Vec<String> = defs
        .iter()
        .filter(|d| {
            d.faces
                .iter()
                .any(|f| f.type_line.has(mtg_cards::CardType::Land))
        })
        .flat_map(|d| {
            d.faces
                .iter()
                .map(|f| f.name.clone())
                .chain(std::iter::once(d.name.clone()))
        })
        .collect();
    let idle_ok: Vec<String> = defs
        .iter()
        .filter(|d| {
            use mtg_engine::script::{TargetKind, Who};
            let opp_only = |t: &mtg_engine::script::TargetSpec| {
                t.kind == TargetKind::Spell
                    || t.kind == TargetKind::Opponent
                    || t.filter.controller == Some(Who::Opponents)
            };
            let targeted = d.faces.iter().any(|f| {
                f.spell
                    .as_ref()
                    .map(|s| !s.targets.is_empty() || s.modes.iter().any(|m| !m.0.is_empty()))
                    .unwrap_or(false)
            });
            let only_opponents = d.faces.iter().any(|f| {
                f.spell
                    .as_ref()
                    .map(|s| {
                        (!s.targets.is_empty() && s.targets.iter().all(opp_only))
                            || (!s.modes.is_empty()
                                && s.modes
                                    .iter()
                                    .all(|m| !m.0.is_empty() && m.0.iter().all(opp_only)))
                    })
                    .unwrap_or(false)
            });
            only_opponents
                || (targeted && d.tags.iter().any(|t| t == "removal" || t == "counterspell"))
        })
        .map(|d| d.name.clone())
        .collect();
    let mut anomalies = crate::anomaly::detect(
        &results,
        &games,
        &lands,
        &m.plan.hold_up,
        &idle_ok,
        m.scenario.opponents as i32 * m.scenario.opponent_life,
    );
    if m.games >= 50 {
        anomalies.extend(crate::anomaly::determinism_check(db, m, &games, 5));
    }
    Ok(RunOutput {
        anomalies,
        results,
        fidelity,
        games,
        elapsed_secs: t0.elapsed().as_secs_f64(),
    })
}
