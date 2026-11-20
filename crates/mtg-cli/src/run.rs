//! `mtg run` and `mtg replay`.
use crate::commands::{import, load_db, ImportArgs, RunArgs};
use anyhow::{Context, Result};
use mtg_engine::events::EventKind;
use mtg_sim::decks::UnsupportedPolicy;
use mtg_sim::goldfish::GoldfishScenario;
use mtg_sim::manifest::{Manifest, MANIFEST_SCHEMA};
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn run(snapshot: &Option<PathBuf>, a: &RunArgs, json: bool) -> Result<()> {
    let db = load_db(snapshot)?;
    let (manifest, out_dir) = match &a.manifest {
        Some(mp) => {
            let m: Manifest = serde_json::from_str(&std::fs::read_to_string(mp)?).with_context(|| format!("reading manifest {}", mp.display()))?;
            let dir = a.out.clone().unwrap_or_else(|| mp.parent().map(|p| p.with_file_name(format!("{}-rerun", p.file_name().unwrap().to_string_lossy()))).unwrap_or_else(|| PathBuf::from("runs/rerun")));
            (m, dir)
        }
        None => {
            let input = a.input.clone().ok_or_else(|| anyhow::anyhow!("give a deck file or --manifest"))?;
            let (deck, report) = import(&db, &ImportArgs { input: input.clone(), commanders: a.commanders.clone(), out: None, strict: false })?;
            if deck.commanders.is_empty() {
                anyhow::bail!("no commander found in {input}. Next step: add a 'Commander' section or pass --commander NAME.\n{}", report.to_text());
            }
            let policy = match a.policy.as_str() {
                "strict" => UnsupportedPolicy::Strict,
                "stub" => UnsupportedPolicy::Stub,
                other => anyhow::bail!("unknown policy '{other}' (use stub or strict)"),
            };
            let plan = match &a.plan {
                Some(p) => serde_json::from_str(&std::fs::read_to_string(p)?).with_context(|| format!("reading plan {}", p.display()))?,
                None => {
                    let mut t = mtg_sim::decks::DefTable::with_forge(mtg_sim::scripts::default_forge());
                    let l = mtg_sim::decks::load_deck(&db, &deck, &mut t, UnsupportedPolicy::Stub)?;
                    mtg_sim::plan::generate(&deck.id, &deck.name, &t.defs, &l.commanders, &l.library)
                }
            };
            let m = Manifest {
                schema: MANIFEST_SCHEMA,
                engine_version: mtg_engine::game::ENGINE_VERSION.into(),
                compiler_version: mtg_engine::behavior::COMPILER_VERSION.into(),
                script_set: mtg_sim::scripts::script_set_id(mtg_sim::scripts::default_forge().as_deref()),
                tagger_version: mtg_cards::tags::TAGGER_VERSION.into(),
                pilot_version: mtg_sim::heuristic::PILOT_VERSION.into(),
                data_snapshot: db.snapshot_id.clone(),
                scenario_kind: "goldfish".into(),
                scenario: GoldfishScenario { opponents: a.opponents, opponent_life: 40, turn_limit: a.turns, free_mulligan: true },
                games: a.games,
                master_seed: a.seed,
                policy,
                deck: deck.clone(),
                plan,
                metrics: vec!["speed".into(), "mana".into(), "consistency".into(), "cards".into(), "failures".into()],
            };
            let stem = Path::new(&input).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "deck".into());
            (m, a.out.clone().unwrap_or_else(|| PathBuf::from(format!("runs/{stem}-s{}", a.seed))))
        }
    };
    std::fs::create_dir_all(&out_dir)?;
    let total = manifest.games;
    let progress = move |d: usize| {
        if d % 100 == 0 || d == total {
            eprint!("\r{d}/{total} games");
        }
    };
    let out = mtg_sim::manifest::run(&db, &manifest, &[], Some(&progress))?;
    eprintln!();
    std::fs::write(out_dir.join("manifest.json"), serde_json::to_string_pretty(&manifest)?)?;
    std::fs::write(out_dir.join("results.json"), serde_json::to_string_pretty(&out.results)?)?;
    std::fs::write(out_dir.join("fidelity.json"), serde_json::to_string_pretty(&out.fidelity)?)?;
    {
        let f = std::fs::File::create(out_dir.join("games.jsonl.gz"))?;
        let mut w = flate2::write::GzEncoder::new(std::io::BufWriter::new(f), flate2::Compression::default());
        for g in &out.games {
            serde_json::to_writer(&mut w, g)?;
            w.write_all(b"\n")?;
        }
        w.finish()?;
    }
    let md = mtg_sim::report::markdown(&manifest, &out.results, &out.fidelity, out.elapsed_secs, &out_dir.display().to_string());
    std::fs::write(out_dir.join("report.md"), &md)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({"results": out.results, "fidelity": out.fidelity, "run_dir": out_dir}))?);
    } else {
        // Print the summary section.
        let summary: String = md.split("## Kill turn").next().unwrap_or("").to_string();
        print!("{summary}");
        println!("Full report: {}", out_dir.join("report.md").display());
    }
    Ok(())
}

pub fn replay(snapshot: &Option<PathBuf>, run_dir: &Path, game: usize, all: bool, json: bool) -> Result<()> {
    let db = load_db(snapshot)?;
    let m: Manifest = serde_json::from_str(&std::fs::read_to_string(run_dir.join("manifest.json")).with_context(|| format!("no manifest.json in {}", run_dir.display()))?)?;
    if game >= m.games {
        anyhow::bail!("run has {} games (0-{}); game {game} does not exist", m.games, m.games - 1);
    }
    let (defs, loaded) = mtg_sim::manifest::prepare(&db, &m)?;
    let mut pilot = mtg_sim::heuristic::HeuristicPilot::new(m.plan.clone());
    let g = mtg_sim::goldfish::play_game(game, m.game_seed(game), defs, &loaded.commanders, &loaded.library, &m.scenario, &mut pilot, true);
    // Verify against the stored game.
    let stored_hash = read_game_hash(run_dir, game);
    let verified = match &stored_hash {
        Some(h) if *h == g.final_hash => "replay matches the recorded game (state hash identical)".to_string(),
        Some(h) => format!("WARNING: replay hash {} differs from recorded {}; engine, pilot or data changed", g.final_hash, h),
        None => "recorded game not found; showing fresh simulation".to_string(),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&g.events)?);
        return Ok(());
    }
    println!("Game {game} of {} (seed {}): {}, {} turns. {verified}.", run_dir.display(), g.seed, g.outcome, g.turns);
    println!("Kill turn: {}. Failure classification: {}.", g.kill_turn.map(|t| t.to_string()).unwrap_or("none".into()), g.failure.clone().unwrap_or_default());
    let mut reason: Option<String> = None;
    for e in &g.events {
        let line = match &e.kind {
            EventKind::TurnStart { player: 0, player_turn } => {
                let s = g.samples.iter().find(|s| s.turn == *player_turn);
                let board = s.map(|s| format!("  [lands {}, mana {}, hand {}, artifacts {}, creatures {}, power {}]", s.lands, s.mana, s.hand, s.artifacts, s.creatures, s.power)).unwrap_or_default();
                Some(format!("\n== Turn {player_turn} =={board}"))
            }
            EventKind::PilotReason { reason: r, .. } => {
                reason = Some(r.clone());
                None
            }
            EventKind::Keep { hand, mulligans, .. } => Some(format!("Keep after {mulligans} mulligan(s): {}{}", hand.join(", "), reason.take().map(|r| format!("   <- {r}")).unwrap_or_default())),
            EventKind::Mulligan { count, .. } => Some(format!("Mulligan #{count}{}", reason.take().map(|r| format!("   <- {r}")).unwrap_or_default())),
            EventKind::Draw { name, .. } => Some(format!("  draw {name}")),
            EventKind::LandPlayed { name, .. } => Some(format!("  play land {name}{}", reason.take().map(|r| format!("   <- {r}")).unwrap_or_default())),
            EventKind::SpellCast { name, cost, from, .. } => Some(format!("  cast {name} for {cost}{}{}", if *from == mtg_engine::Zone::Command { " from the command zone" } else { "" }, reason.take().map(|r| format!("   <- {r}")).unwrap_or_default())),
            EventKind::AbilityActivated { name, ability, .. } => Some(format!("  activate {name}: {ability}{}", reason.take().map(|r| format!("   <- {r}")).unwrap_or_default())),
            EventKind::TriggerQueued { name, text, .. } => Some(format!("  trigger {name}: {text}")),
            EventKind::TokenCreated { name, .. } => Some(format!("  token {name} created")),
            EventKind::Attack { name, target, .. } => Some(format!("  attack {target} with {name}")),
            EventKind::Damage { source_name, target, amount, .. } => Some(format!("  {source_name} deals {amount} to {target}")),
            EventKind::PlayerLost { player, reason: r } => Some(format!("  player {player} eliminated: {r}")),
            EventKind::GameOver { outcome, turn } => Some(format!("\nGame over on turn {turn}: {outcome}")),
            EventKind::Resolve { name, .. } if all => Some(format!("  resolve {name}")),
            EventKind::ZoneChange { name, from, to, .. } if all => Some(format!("  {name}: {from:?} -> {to:?}")),
            EventKind::EffectApplied { source_name, effect } if all => Some(format!("  {source_name}: {effect}")),
            EventKind::Decision { action, .. } if all => Some(format!("  decision {action}")),
            _ => None,
        };
        if let Some(l) = line {
            println!("{l}");
        }
    }
    Ok(())
}

fn read_game_hash(run_dir: &Path, game: usize) -> Option<String> {
    let f = std::fs::File::open(run_dir.join("games.jsonl.gz")).ok()?;
    let r = std::io::BufReader::new(flate2::read::GzDecoder::new(f));
    for line in std::io::BufRead::lines(r).map_while(Result::ok) {
        let v: serde_json::Value = serde_json::from_str(&line).ok()?;
        if v["index"].as_u64() == Some(game as u64) {
            return v["final_hash"].as_str().map(String::from);
        }
    }
    None
}
