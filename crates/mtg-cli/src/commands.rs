use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use mtg_cards::deck::{import_text, ImportOptions, InputFormat};
use mtg_cards::{scryfall, CardDb};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(name = "mtg", version, about = "Commander deck playtesting simulator")]
struct Cli {
    /// Card data snapshot file (default: $MTG_TESTER_DATA/snapshot.json.gz or ./.cache/snapshot.json.gz)
    #[arg(long, global = true)]
    snapshot: Option<PathBuf>,
    /// Machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,
    /// Without a command, `mtg` sets itself up if needed and opens the web interface.
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Card data commands
    Cards {
        #[command(subcommand)]
        cmd: CardsCmd,
    },
    /// Import a deck (file path, '-' for stdin, or a Moxfield/Archidekt URL) and print the resolution report
    Import(ImportArgs),
    /// Validate a deck for Commander legality
    Validate(ImportArgs),
    /// Learn tag-brain weights from counterfactual rollouts over reference decks for popular commanders
    Learn {
        /// Number of commanders (most popular first) to build reference decks for
        #[arg(long, default_value_t = 30)]
        commanders: usize,
        #[arg(long, default_value_t = 40)]
        games_per_deck: usize,
        #[arg(long, default_value_t = 0.35)]
        sample_rate: f64,
        /// Commanders to exclude (hold-out decks for evaluation)
        #[arg(long = "exclude")]
        exclude: Vec<String>,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        /// Output (default: $MTG_TESTER_DATA/learned-tag-weights.json)
        #[arg(long, short)]
        out: Option<PathBuf>,
        /// Rebuild the rules from a saved statistics file (learned-tag-weights.stats.json)
        /// instead of simulating
        #[arg(long)]
        from_stats: Option<PathBuf>,
    },
    /// Train the learned ranker from look-ahead search on reference decks
    TrainRanker {
        #[arg(long, default_value_t = 30)]
        commanders: usize,
        #[arg(long, default_value_t = 12)]
        games_per_deck: usize,
        /// Commanders to exclude (hold-out decks for evaluation)
        #[arg(long = "exclude")]
        exclude: Vec<String>,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        /// Output (default: $MTG_TESTER_DATA/ranker.json)
        #[arg(long, short)]
        out: Option<PathBuf>,
        /// Reuse samples saved by an earlier run (ranker-samples.json.gz next to the output)
        #[arg(long)]
        from_samples: bool,
    },
    /// Local web UI: runs, reports, replay viewer, deck import
    Serve {
        #[arg(long, default_value = "127.0.0.1:8080")]
        addr: String,
        /// Folder with run results (default: runs, or runs next to the program in a release)
        #[arg(long)]
        runs: Option<PathBuf>,
        /// Open the browser
        #[arg(long)]
        open: bool,
    },
    /// Run the pilot benchmark positions (with and without the tag brain)
    Bench,
    /// Generate a reference deck for a commander (popular cards by role template)
    Generate {
        #[arg(long)]
        commander: String,
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Card script commands
    Scripts {
        #[command(subcommand)]
        cmd: ScriptsCmd,
    },
    /// Generate the Plan Profile for a deck (editable JSON)
    Plan {
        input: String,
        #[arg(long = "commander")]
        commanders: Vec<String>,
        /// Output file (default: <deck>.plan.json next to the deck)
        #[arg(long, short)]
        out: Option<PathBuf>,
    },
    /// Run a goldfish experiment
    Run(RunArgs),
    /// Play a deck in both engines (ours and Forge) and compare the results
    Crosscheck(CrosscheckArgs),
    /// Full AI pod: your deck against up to three real opponent decks, all piloted
    Pod {
        decks: Vec<String>,
        #[arg(long, default_value_t = 500)]
        games: usize,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        #[arg(long, default_value_t = 60)]
        turns: u32,
        #[arg(long, short)]
        out: Option<PathBuf>,
    },
    /// Suggest validated card swaps
    Optimize {
        input: String,
        #[arg(long, default_value_t = 3)]
        max_swaps: usize,
        /// Never cut these cards
        #[arg(long = "keep")]
        keep: Vec<String>,
        /// Allow changing lands
        #[arg(long)]
        unlock_mana_base: bool,
        #[arg(long, default_value_t = 3)]
        bracket: u8,
        #[arg(long, default_value_t = 200)]
        screen_games: usize,
        #[arg(long, default_value_t = 800)]
        validate_games: usize,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        #[arg(long, short)]
        out: Option<PathBuf>,
    },
    /// Resilience: the deck with and without scripted opponent disruption (paired)
    Resilience(ResilienceArgs),
    /// Paired A/B comparison of two decks (same seeds, aligned libraries)
    Compare(CompareArgs),
    /// Print the report of a finished run
    Report { run_dir: PathBuf },
    /// Re-simulate one game of a run and print it step by step with pilot reasoning
    Replay {
        run_dir: PathBuf,
        #[arg(long)]
        game: usize,
        /// Show every engine event, not only the main ones
        #[arg(long)]
        all: bool,
    },
    /// Card implementation coverage: for a deck (fidelity report) or the whole card pool
    Coverage {
        /// Deck file or URL; omit for the whole card pool
        input: Option<String>,
        #[arg(long, default_value_t = 30)]
        top: usize,
    },
}

#[derive(clap::Args)]
pub struct ImportArgs {
    pub input: String,
    /// Commander name(s), overrides detection
    #[arg(long = "commander")]
    pub commanders: Vec<String>,
    /// Write the resolved deck as JSON to this file
    #[arg(long, short)]
    pub out: Option<PathBuf>,
    /// Treat warnings as errors (validate)
    #[arg(long)]
    pub strict: bool,
}

#[derive(clap::Args)]
pub struct RunArgs {
    /// Deck file or URL (omit when using --manifest)
    pub input: Option<String>,
    /// Re-run an existing manifest exactly
    #[arg(long)]
    pub manifest: Option<PathBuf>,
    #[arg(long = "commander")]
    pub commanders: Vec<String>,
    #[arg(long, default_value_t = 1000)]
    pub games: usize,
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    #[arg(long, default_value_t = 3)]
    pub opponents: usize,
    #[arg(long, default_value_t = 20)]
    pub turns: u32,
    /// Plan Profile file (default: generate)
    #[arg(long)]
    pub plan: Option<PathBuf>,
    /// Scripted opponent preset (casual, mid, high, cedh); omit for a pure goldfish
    #[arg(long)]
    pub preset: Option<String>,
    /// Unsupported-card policy: stub (default) or strict
    #[arg(long, default_value = "stub")]
    pub policy: String,
    /// Output directory (default: runs/<deck>-<seed>)
    #[arg(long, short)]
    pub out: Option<PathBuf>,
    /// Look-ahead search on close calls (slower, stronger play)
    #[arg(long)]
    pub search: bool,
    /// Tune a ranker on this deck first (about a minute); used only if it beats the heuristic
    /// on held-out games
    #[arg(long)]
    pub tune: bool,
    /// Engine: auto (Forge when the deck has cards our engine can't fully play), ours, forge,
    /// ironsmith
    #[arg(long, default_value = "auto")]
    pub engine: String,
    /// Starting life for every player (40 for Commander; 30 for Pauper EDH)
    #[arg(long, default_value_t = 40)]
    pub life: i32,
}

#[derive(clap::Args)]
pub struct CrosscheckArgs {
    /// Deck file or URL
    pub input: String,
    /// Games in our engine
    #[arg(long, default_value_t = 500)]
    pub games: usize,
    /// Games in Forge (about 5 games per minute per core)
    #[arg(long, default_value_t = 200)]
    pub forge_games: usize,
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    #[arg(long, default_value_t = 3)]
    pub opponents: usize,
    #[arg(long, default_value_t = 20)]
    pub turns: u32,
    /// Output directory (default: runs/<deck>-crosscheck-s<seed>)
    #[arg(long, short)]
    pub out: Option<PathBuf>,
}

#[derive(clap::Args)]
pub struct ResilienceArgs {
    pub input: String,
    #[arg(long, default_value = "mid")]
    pub preset: String,
    #[arg(long, default_value_t = 1000)]
    pub games: usize,
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    #[arg(long, default_value_t = 3)]
    pub opponents: usize,
    #[arg(long, default_value_t = 20)]
    pub turns: u32,
    #[arg(long, short)]
    pub out: Option<PathBuf>,
}

#[derive(clap::Args)]
pub struct CompareArgs {
    pub deck_a: String,
    pub deck_b: String,
    #[arg(long, default_value_t = 1000)]
    pub games: usize,
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    #[arg(long, default_value_t = 3)]
    pub opponents: usize,
    #[arg(long, default_value_t = 20)]
    pub turns: u32,
    /// Use independent seeds for B (control; pairing is the default)
    #[arg(long)]
    pub independent: bool,
    /// Keep adding batches of --games until the kill-turn CI half-width is at most this
    #[arg(long)]
    pub until_half_width: Option<f64>,
    #[arg(long)]
    pub max_games: Option<usize>,
    #[arg(long, short)]
    pub out: Option<PathBuf>,
}

#[derive(Subcommand)]
enum ScriptsCmd {
    /// Index Forge card scripts (GPL-3.0) from a Forge checkout's forge-gui/res directory
    ImportForge {
        res_dir: PathBuf,
        /// Forge git commit of the checkout (recorded in manifests)
        #[arg(long)]
        commit: String,
        /// Output index (default: $MTG_TESTER_DATA/forge-index.json.gz)
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum CardsCmd {
    /// Download Scryfall bulk data (Oracle Cards, Rulings) and build a snapshot
    Update {
        /// Reuse files already downloaded to the cache directory
        #[arg(long)]
        offline: bool,
    },
    /// Show one card as the engine sees it
    Show { name: String },
    /// Snapshot information
    Info,
    /// Write a small snapshot (for tests/fixtures): named cards from deck files plus a deterministic sample
    Subset {
        #[arg(long)]
        out: PathBuf,
        /// Deck files whose cards must be included
        #[arg(long)]
        deck: Vec<String>,
        /// Number of additional commander-legal cards sampled deterministically
        #[arg(long, default_value_t = 800)]
        sample: usize,
    },
}

pub fn load_db(path: &Option<PathBuf>) -> Result<CardDb> {
    let p = path
        .clone()
        .unwrap_or_else(mtg_cards::default_snapshot_path);
    if !p.exists() {
        anyhow::bail!(
            "card data snapshot not found at {}. Next step: run `mtg cards update`.",
            p.display()
        );
    }
    let db = CardDb::from_snapshot(scryfall::load_snapshot(&p)?);
    mtg_sim::scripts::install_subtypes(&db);
    Ok(db)
}

pub fn read_deck_input(input: &str) -> Result<(String, String)> {
    if input.starts_with("http://") || input.starts_with("https://") {
        let (name, text) = mtg_cards::deck::fetch_deck_url(input)?;
        return Ok((name, text));
    }
    let text = if input == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)?;
        s
    } else {
        std::fs::read_to_string(input).with_context(|| format!("reading deck file {input}"))?
    };
    let name = Path::new(input)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "deck".into());
    Ok((name, text))
}

pub fn import(
    db: &CardDb,
    a: &ImportArgs,
) -> Result<(mtg_cards::Deck, mtg_cards::deck::ResolutionReport)> {
    let (name, text) = read_deck_input(&a.input)?;
    let fmt = if a.input.ends_with(".dek") {
        InputFormat::MtgoDek
    } else if a.input.ends_with(".csv") {
        InputFormat::Csv
    } else {
        InputFormat::Auto
    };
    import_text(
        db,
        &text,
        fmt,
        &ImportOptions {
            commanders: a.commanders.clone(),
            deck_name: Some(name),
            source: Some(a.input.clone()),
        },
    )
}

/// True when started without a command (double-click / plain `mtg`).
pub fn started_plain() -> bool {
    std::env::args().len() <= 1
}

/// First-time setup if needed, then the web interface on a free local port, opened in the browser.
fn start(snapshot: &Option<PathBuf>) -> Result<()> {
    eprintln!(
        "mtg-tester {} — Commander deck playtesting",
        env!("CARGO_PKG_VERSION")
    );
    let snap = snapshot
        .clone()
        .unwrap_or_else(mtg_cards::default_snapshot_path);
    if !snap.exists() {
        eprintln!(
            "First start: downloading the card database from Scryfall (about 25 MB, once)..."
        );
        std::fs::create_dir_all(mtg_cards::data_dir())?;
        cards_update(false, snapshot).context(
            "could not download the card data. Check your internet connection and start again",
        )?;
    }
    if mtg_sim::scripts::default_forge().is_none() {
        eprintln!(
            "Note: Forge card scripts were not found in {}; fewer cards are fully simulated.",
            mtg_cards::data_dir().display()
        );
    }
    let port = (8080..8100)
        .find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .ok_or_else(|| anyhow::anyhow!("no free port between 8080 and 8099"))?;
    let runs = mtg_cards::runs_dir();
    std::fs::create_dir_all(&runs)?;
    crate::serve::serve_opts(snapshot, &format!("127.0.0.1:{port}"), &runs, true)
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    let Some(cmd) = &cli.cmd else {
        return start(&cli.snapshot);
    };
    match cmd {
        Cmd::Cards { cmd } => match cmd {
            CardsCmd::Update { offline } => cards_update(*offline, &cli.snapshot),
            CardsCmd::Info => {
                let db = load_db(&cli.snapshot)?;
                println!(
                    "snapshot {} ({} cards, Scryfall data from {})",
                    db.snapshot_id,
                    db.len(),
                    db.source_updated_at
                );
                Ok(())
            }
            CardsCmd::Subset { out, deck, sample } => {
                let p = cli
                    .snapshot
                    .clone()
                    .unwrap_or_else(mtg_cards::default_snapshot_path);
                let snap = scryfall::load_snapshot(&p)?;
                let db = CardDb::from_snapshot(snap.clone());
                let mut keep: std::collections::BTreeSet<String> =
                    std::collections::BTreeSet::new();
                for f in deck {
                    let (d, _) = import(
                        &db,
                        &ImportArgs {
                            input: f.clone(),
                            commanders: vec![],
                            out: None,
                            strict: false,
                        },
                    )?;
                    for e in d
                        .commanders
                        .iter()
                        .chain(&d.mainboard)
                        .chain(&d.maybeboard)
                        .chain(&d.sideboard)
                    {
                        keep.insert(e.oracle_id.clone());
                    }
                }
                let mut legal: Vec<&mtg_cards::Card> = snap
                    .cards
                    .iter()
                    .filter(|c| c.commander_legality == mtg_cards::model::Legality::Legal)
                    .collect();
                legal.sort_by_key(|c| mtg_engine::rng::fnv1a64(&c.oracle_id));
                for c in legal.iter().take(*sample) {
                    keep.insert(c.oracle_id.clone());
                }
                for c in &snap.cards {
                    if c.is_basic_land() {
                        keep.insert(c.oracle_id.clone());
                    }
                }
                let mut sub = snap.clone();
                sub.cards.retain(|c| keep.contains(&c.oracle_id));
                sub.tokens.clear();
                sub.rulings.clear();
                sub.source = format!("subset of {} ({} cards)", snap.snapshot_id, sub.cards.len());
                scryfall::save_snapshot(&sub, out)?;
                eprintln!("wrote {} cards to {}", sub.cards.len(), out.display());
                Ok(())
            }
            CardsCmd::Show { name } => {
                let db = load_db(&cli.snapshot)?;
                let r = db
                    .resolve(name)
                    .ok_or_else(|| anyhow::anyhow!("no card matches '{name}'"))?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&*r.card)?);
                } else {
                    let c = &r.card;
                    println!("{}  {}", c.name, c.faces[0].mana_cost);
                    for f in &c.faces {
                        println!(
                            "  [{}] {}\n  {}",
                            f.name,
                            f.type_line_raw,
                            f.oracle_text.replace('\n', "\n  ")
                        );
                    }
                    println!(
                        "  identity {}  tags: {}",
                        c.color_identity,
                        mtg_cards::tags::derive_tags(c)
                            .into_iter()
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
                Ok(())
            }
        },
        Cmd::Import(a) => {
            let db = load_db(&cli.snapshot)?;
            let (deck, report) = import(&db, a)?;
            if let Some(o) = &a.out {
                std::fs::write(o, serde_json::to_string_pretty(&deck)?)?;
            }
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({"deck": deck, "report": report})
                    )?
                );
            } else {
                print!("{}", report.to_text());
                println!(
                    "Deck '{}' id {}: {} commander(s), {} main deck cards, {} unresolved",
                    deck.name,
                    deck.id,
                    deck.commanders.len(),
                    deck.main_count(),
                    deck.unresolved.len()
                );
            }
            Ok(())
        }
        Cmd::Plan {
            input,
            commanders,
            out,
        } => {
            let db = load_db(&cli.snapshot)?;
            let (deck, _) = import(
                &db,
                &ImportArgs {
                    input: input.clone(),
                    commanders: commanders.clone(),
                    out: None,
                    strict: false,
                },
            )?;
            let mut table = mtg_sim::decks::DefTable::with_forge(mtg_sim::scripts::default_forge());
            let loaded = mtg_sim::decks::load_deck(
                &db,
                &deck,
                &mut table,
                mtg_sim::decks::UnsupportedPolicy::Stub,
            )?;
            let plan = mtg_sim::plan::generate(
                &deck.id,
                &deck.name,
                &table.defs,
                &loaded.commanders,
                &loaded.library,
            );
            let path = out.clone().unwrap_or_else(|| {
                PathBuf::from(format!("{}.plan.json", input.trim_end_matches(".txt")))
            });
            std::fs::write(&path, serde_json::to_string_pretty(&plan)?)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                println!(
                    "Plan Profile (generated; edit and save to override) -> {}",
                    path.display()
                );
                println!(
                    "  archetypes: {}",
                    plan.archetypes
                        .iter()
                        .map(|(a, s)| format!("{a} {s:.2}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                println!("  commander role: {}", plan.commander_role);
                println!("  key engines: {}", plan.key_engines.join(", "));
                println!("  win conditions: {}", plan.win_conditions.join("; "));
                println!(
                    "  mulligan: keep {}-{} lands with a play of mana value <= {}",
                    plan.mulligan.min_lands, plan.mulligan.max_lands, plan.mulligan.need_play_by_mv
                );
                for e in &plan.evidence {
                    println!("  evidence: {e}");
                }
            }
            Ok(())
        }
        Cmd::Run(a) => crate::run::run(&cli.snapshot, a, cli.json),
        Cmd::Crosscheck(a) => crate::run::crosscheck(&cli.snapshot, a),
        Cmd::Learn {
            commanders,
            games_per_deck,
            sample_rate,
            exclude,
            seed,
            out,
            from_stats,
        } => {
            let mut total: std::collections::BTreeMap<String, mtg_sim::learn::Stat> =
                Default::default();
            let mut used = 0;
            if let Some(f) = from_stats {
                total = serde_json::from_str(&std::fs::read_to_string(f)?)?;
            } else {
                let db = load_db(&cli.snapshot)?;
                let forge = mtg_sim::scripts::default_forge();
                let excl: Vec<String> = exclude
                    .iter()
                    .map(|e| mtg_cards::db::normalize_name(e))
                    .collect();
                let mut cmds: Vec<_> = db
                    .cards()
                    .iter()
                    .filter(|c| {
                        c.commander.can_be_commander
                            && c.commander_legality == mtg_cards::model::Legality::Legal
                            && c.edhrec_rank.is_some()
                    })
                    .collect();
                cmds.sort_by_key(|c| c.edhrec_rank.unwrap());
                for c in cmds {
                    if used >= *commanders {
                        break;
                    }
                    if excl
                        .iter()
                        .any(|e| mtg_cards::db::normalize_name(&c.name).starts_with(e.as_str()))
                    {
                        continue;
                    }
                    let Ok(deck) = mtg_sim::decks::reference_deck(&db, &c.name) else {
                        continue;
                    };
                    let mut t = mtg_sim::decks::DefTable::with_forge(forge.clone());
                    let Ok(l) = mtg_sim::decks::load_deck(
                        &db,
                        &deck,
                        &mut t,
                        mtg_sim::decks::UnsupportedPolicy::Stub,
                    ) else {
                        continue;
                    };
                    let plan = mtg_sim::plan::generate(
                        &deck.id,
                        &deck.name,
                        &t.defs,
                        &l.commanders,
                        &l.library,
                    );
                    let defs = t.freeze();
                    used += 1;
                    for (si, preset) in [None, Some("mid")].iter().enumerate() {
                        let mut sc = mtg_sim::goldfish::GoldfishScenario::default();
                        sc.disruption = preset.map(|p| mtg_sim::opponents::preset(p).unwrap().0);
                        let cfg = mtg_sim::learn::LearnConfig {
                            games_per_deck: *games_per_deck,
                            sample_rate: *sample_rate,
                            candidates: 3,
                            seed: seed.wrapping_add((used * 10 + si) as u64),
                            scenario: sc,
                        };
                        let st = mtg_sim::learn::learn_deck(
                            defs.clone(),
                            &l.commanders,
                            &l.library,
                            &plan,
                            &cfg,
                        );
                        for (k, v) in st {
                            let e = total.entry(k).or_default();
                            e.n += v.n;
                            e.sum += v.sum;
                            e.sumsq += v.sumsq;
                        }
                    }
                    eprintln!("{used}: {} done ({} tag/turn cells)", c.name, total.len());
                }
            }
            let learned = mtg_sim::learn::to_rules(&total, 40, 3.0);
            let kb = learned.kb;
            let path = out
                .clone()
                .unwrap_or_else(|| mtg_cards::data_dir().join("learned-tag-weights.json"));
            std::fs::write(&path, serde_json::to_string_pretty(&kb)?)?;
            let ppath = path.with_file_name("learned-phase-weights.json");
            std::fs::write(&ppath, serde_json::to_string_pretty(&learned.phase)?)?;
            println!(
                "{} per-phase tag values -> {}",
                learned.phase.weights.len(),
                ppath.display()
            );
            for (t, v) in learned
                .phase
                .weights
                .iter()
                .filter(|(_, v)| v.iter().any(|x| x.abs() >= 1.0))
                .take(30)
            {
                println!(
                    "  {t:<28} early {:+.2}  mid {:+.2}  late {:+.2}",
                    v[0], v[1], v[2]
                );
            }
            std::fs::write(
                path.with_extension("stats.json"),
                serde_json::to_string(&total)?,
            )?;
            println!(
                "{} learned rules from {} decks -> {}",
                kb.rules.len(),
                used,
                path.display()
            );
            let mut top: Vec<_> = kb.rules.iter().collect();
            top.sort_by(|a, b| b.score.abs().partial_cmp(&a.score.abs()).unwrap());
            for r in top.iter().take(25) {
                println!("  {:+.2}  {}", r.score, r.why);
            }
            Ok(())
        }
        Cmd::TrainRanker {
            commanders,
            games_per_deck,
            exclude,
            seed,
            out,
            from_samples,
        } => {
            let path = out
                .clone()
                .unwrap_or_else(|| mtg_cards::data_dir().join("ranker.json"));
            let spath = path.with_file_name("ranker-samples.json.gz");
            type S = mtg_sim::ranker::Sample;
            let (train, test, used): (Vec<S>, Vec<S>, usize) = if *from_samples {
                let f = flate2::read::GzDecoder::new(std::fs::File::open(&spath)?);
                serde_json::from_reader(f)?
            } else {
                let db = load_db(&cli.snapshot)?;
                let forge = mtg_sim::scripts::default_forge();
                let excl: Vec<String> = exclude
                    .iter()
                    .map(|e| mtg_cards::db::normalize_name(e))
                    .collect();
                let mut cmds: Vec<_> = db
                    .cards()
                    .iter()
                    .filter(|c| {
                        c.commander.can_be_commander
                            && c.commander_legality == mtg_cards::model::Legality::Legal
                            && c.edhrec_rank.is_some()
                    })
                    .collect();
                cmds.sort_by_key(|c| c.edhrec_rank.unwrap());
                let (mut train, mut test) = (vec![], vec![]);
                let mut used = 0;
                for c in cmds {
                    if used >= *commanders {
                        break;
                    }
                    if excl
                        .iter()
                        .any(|e| mtg_cards::db::normalize_name(&c.name).starts_with(e.as_str()))
                    {
                        continue;
                    }
                    let Ok(deck) = mtg_sim::decks::reference_deck(&db, &c.name) else {
                        continue;
                    };
                    let mut t = mtg_sim::decks::DefTable::with_forge(forge.clone());
                    let Ok(l) = mtg_sim::decks::load_deck(
                        &db,
                        &deck,
                        &mut t,
                        mtg_sim::decks::UnsupportedPolicy::Stub,
                    ) else {
                        continue;
                    };
                    let plan = mtg_sim::plan::generate(
                        &deck.id,
                        &deck.name,
                        &t.defs,
                        &l.commanders,
                        &l.library,
                    );
                    let defs = t.freeze();
                    used += 1;
                    let s = mtg_sim::search::collect_samples(
                        defs,
                        &l.commanders,
                        &l.library,
                        &plan,
                        *games_per_deck,
                        seed.wrapping_add(used as u64 * 1000),
                    );
                    // Every fifth deck is held out to measure the fit on unseen decks.
                    if used % 5 == 0 {
                        test.extend(s);
                    } else {
                        train.extend(s);
                    }
                    eprintln!(
                        "{used}: {} ({} training samples, {} test samples)",
                        c.name,
                        train.len(),
                        test.len()
                    );
                }
                let f = flate2::write::GzEncoder::new(
                    std::fs::File::create(&spath)?,
                    flate2::Compression::default(),
                );
                serde_json::to_writer(f, &(&train, &test, used))?;
                (train, test, used)
            };
            // Model selection on the held-out decks: feature sets and regularization.
            let zero = std::collections::BTreeMap::new();
            let (mse0, _, _) = mtg_sim::ranker::evaluate(&zero, &test);
            let mut best: Option<(f64, String, std::collections::BTreeMap<String, f64>, u8)> = None;
            for (fs_name, keep) in [("tags", 0u8), ("tags+phase", 1u8)] {
                let filt = |v: &Vec<S>| -> Vec<S> {
                    v.iter()
                        .map(|s| {
                            let k = |f: &Vec<String>| {
                                f.iter()
                                    .filter(|x| keep == 1 || !x.contains("|ph:"))
                                    .cloned()
                                    .collect::<Vec<_>>()
                            };
                            S {
                                fc: k(&s.fc),
                                fh: k(&s.fh),
                                gain: s.gain,
                            }
                        })
                        .collect()
                };
                let (tr, te) = (filt(&train), filt(&test));
                for l2 in [0.01, 0.05, 0.2, 0.5, 1.0] {
                    for epochs in [1usize, 3, 6] {
                        let w = mtg_sim::ranker::train(&tr, epochs, 0.05, l2);
                        let (mse, acc, _) = mtg_sim::ranker::evaluate(&w, &te);
                        println!("  {fs_name:<11} l2 {l2:<4} epochs {epochs}: test mse {mse:.4} (zero {mse0:.4}), sign accuracy {:.1}%", acc * 100.0);
                        if best.as_ref().map(|b| mse < b.0).unwrap_or(true) {
                            best = Some((
                                mse,
                                format!("{fs_name}, l2 {l2}, {epochs} epochs"),
                                w,
                                keep,
                            ));
                        }
                    }
                }
            }
            let (best_mse, best_cfg, w, _) = best.unwrap();
            let (mse_tr, acc_tr, _) = mtg_sim::ranker::evaluate(&w, &train);
            let (_, acc_te, n_te) = mtg_sim::ranker::evaluate(&w, &test);
            let notes = vec![
                format!("{} training and {} test samples from {used} reference decks (every fifth deck held out)", train.len(), test.len()),
                format!("selected: {best_cfg}"),
                format!("training: mean squared error {mse_tr:.3}, sign accuracy {:.1}%", acc_tr * 100.0),
                format!("held-out decks: mean squared error {best_mse:.3} (always-zero baseline {mse0:.3}), sign accuracy {:.1}% on {n_te} clear cases", acc_te * 100.0),
            ];
            for n in &notes {
                println!("{n}");
            }
            if best_mse >= mse0 {
                println!(
                    "The ranker does not beat predicting zero on held-out decks; not writing it."
                );
                return Ok(());
            }
            let r = mtg_sim::ranker::Ranker {
                version: "ranker-1".into(),
                margin: 0.3,
                weights: w,
                notes,
            };
            std::fs::write(&path, serde_json::to_string_pretty(&r)?)?;
            println!("{} weights -> {}", r.weights.len(), path.display());
            let mut top: Vec<_> = r.weights.iter().collect();
            top.sort_by(|a, b| b.1.abs().partial_cmp(&a.1.abs()).unwrap());
            for (k, v) in top.iter().take(15) {
                println!("  {v:+.3}  {k}");
            }
            Ok(())
        }
        Cmd::Serve { addr, runs, open } => crate::serve::serve_opts(
            &cli.snapshot,
            addr,
            &runs.clone().unwrap_or_else(mtg_cards::runs_dir),
            *open,
        ),
        Cmd::Bench => {
            for brain in [false, true] {
                let r = mtg_sim::bench::run(brain);
                let passed = r.iter().filter(|x| x.passed).count();
                println!(
                    "pilot {} (tag brain {}): {}/{} positions passed",
                    mtg_sim::heuristic::PILOT_VERSION,
                    if brain { "on" } else { "off" },
                    passed,
                    r.len()
                );
                for x in &r {
                    println!(
                        "  [{}] {:<24} {:<18} chose: {:<28} expected: {}",
                        if x.passed { "pass" } else { "FAIL" },
                        x.id,
                        x.skill,
                        x.chose,
                        x.expected
                    );
                }
            }
            Ok(())
        }
        Cmd::Generate { commander, out } => {
            let db = load_db(&cli.snapshot)?;
            let d = mtg_sim::decks::reference_deck(&db, commander)?;
            std::fs::write(out, d.to_text())?;
            let v = mtg_cards::validate::validate(&db, &d);
            println!(
                "wrote {} ({} cards) to {}; validation: {}",
                d.name,
                d.total_count(),
                out.display(),
                if v.legal {
                    "legal".to_string()
                } else {
                    v.issues
                        .iter()
                        .map(|i| i.message.clone())
                        .collect::<Vec<_>>()
                        .join("; ")
                }
            );
            Ok(())
        }
        Cmd::Compare(a) => crate::run::compare(&cli.snapshot, a, cli.json),
        Cmd::Resilience(a) => crate::run::resilience(&cli.snapshot, a, cli.json),
        Cmd::Optimize {
            input,
            max_swaps,
            keep,
            unlock_mana_base,
            bracket,
            screen_games,
            validate_games,
            seed,
            out,
        } => {
            let db = load_db(&cli.snapshot)?;
            let m = crate::run::build_manifest(
                &db,
                input,
                &[],
                *screen_games,
                *seed,
                3,
                20,
                None,
                "stub",
            )?;
            let c = mtg_sim::optimize::Constraints {
                max_swaps: *max_swaps,
                must_keep: keep.clone(),
                lock_mana_base: !*unlock_mana_base,
                bracket: *bracket,
                screen_games: *screen_games,
                validate_games: *validate_games,
                ..Default::default()
            };
            let r = mtg_sim::optimize::optimize(&db, &m, &c)?;
            let dir = out
                .clone()
                .unwrap_or_else(|| mtg_cards::runs_dir().join(format!("optimize-s{seed}")));
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join("optimize.json"), serde_json::to_string_pretty(&r)?)?;
            std::fs::write(dir.join("manifest.json"), serde_json::to_string_pretty(&m)?)?;
            let md = r.to_markdown();
            std::fs::write(dir.join("optimize.md"), &md)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                print!("{md}");
            }
            Ok(())
        }
        Cmd::Pod {
            decks,
            games,
            seed,
            turns,
            out,
        } => {
            if decks.len() < 2 || decks.len() > 6 {
                anyhow::bail!("give 2 to 6 deck files (your deck first)");
            }
            let db = load_db(&cli.snapshot)?;
            let mut ds = vec![];
            for d in decks {
                let m = crate::run::build_manifest(&db, d, &[], 1, *seed, 1, 20, None, "stub")?;
                ds.push((m.deck, m.plan));
            }
            let (r, gs) = mtg_sim::pod::run_pod(&db, &ds, *games, *seed, *turns)?;
            let dir = out
                .clone()
                .unwrap_or_else(|| mtg_cards::runs_dir().join(format!("pod-s{seed}")));
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join("pod.json"), serde_json::to_string_pretty(&r)?)?;
            std::fs::write(dir.join("games.json"), serde_json::to_string(&gs)?)?;
            let md = r.to_markdown();
            std::fs::write(dir.join("pod.md"), &md)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                print!("{md}");
            }
            Ok(())
        }
        Cmd::Scripts {
            cmd:
                ScriptsCmd::ImportForge {
                    res_dir,
                    commit,
                    out,
                },
        } => {
            let idx = mtg_sim::scripts::ForgeIndex::from_dir(res_dir, commit)?;
            let path = out
                .clone()
                .unwrap_or_else(|| mtg_cards::data_dir().join("forge-index.json.gz"));
            idx.save(&path)?;
            println!(
                "indexed {} Forge card scripts and {} token scripts (commit {}) -> {}",
                idx.cards.len(),
                idx.tokens.len(),
                commit,
                path.display()
            );
            Ok(())
        }
        Cmd::Report { run_dir } => {
            print!(
                "{}",
                std::fs::read_to_string(run_dir.join("report.md"))
                    .with_context(|| format!("no report.md in {}", run_dir.display()))?
            );
            Ok(())
        }
        Cmd::Replay { run_dir, game, all } => {
            crate::run::replay(&cli.snapshot, run_dir, *game, *all, cli.json)
        }
        Cmd::Coverage { input, top } => {
            let db = load_db(&cli.snapshot)?;
            match input {
                Some(i) => {
                    let (deck, _) = import(
                        &db,
                        &ImportArgs {
                            input: i.clone(),
                            commanders: vec![],
                            out: None,
                            strict: false,
                        },
                    )?;
                    let mut table =
                        mtg_sim::decks::DefTable::with_forge(mtg_sim::scripts::default_forge());
                    let loaded = mtg_sim::decks::load_deck(
                        &db,
                        &deck,
                        &mut table,
                        mtg_sim::decks::UnsupportedPolicy::Stub,
                    )?;
                    let mut cards = vec![];
                    for &c in &loaded.commanders {
                        cards.push((&table.defs[c as usize], 1, true));
                    }
                    let mut counts: std::collections::BTreeMap<u32, u32> = Default::default();
                    for &c in &loaded.library {
                        *counts.entry(c).or_default() += 1;
                    }
                    for (c, n) in counts {
                        cards.push((&table.defs[c as usize], n, false));
                    }
                    let mut r =
                        mtg_sim::fidelity::deck_report(&cards, None, &loaded.removed, "stub");
                    r.compiler = mtg_sim::scripts::script_set_id(
                        mtg_sim::scripts::default_forge().as_deref(),
                    );
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&r)?);
                    } else {
                        print!("{}", r.to_text(*top));
                    }
                }
                None => {
                    let defs: Vec<(mtg_engine::CardDef, Option<u32>)> = db
                        .cards()
                        .iter()
                        .filter(|c| c.commander_legality == mtg_cards::model::Legality::Legal)
                        .map(|c| {
                            (
                                mtg_sim::scripts::best_def(
                                    c,
                                    mtg_sim::scripts::default_forge().as_deref(),
                                )
                                .0,
                                c.edhrec_rank,
                            )
                        })
                        .collect();
                    let cov = mtg_sim::fidelity::pool_coverage(&defs, *top);
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&cov)?);
                    } else {
                        println!(
                            "Coverage of {} commander-legal cards ({}):",
                            cov.cards,
                            mtg_sim::scripts::script_set_id(
                                mtg_sim::scripts::default_forge().as_deref()
                            )
                        );
                        for (k, v) in &cov.by_tier {
                            println!(
                                "  tier {k}: {v} cards ({:.1}%), {:.1}% popularity-weighted",
                                100.0 * *v as f64 / cov.cards as f64,
                                cov.popularity_weighted.get(k).unwrap_or(&0.0)
                            );
                        }
                        println!("Most common inert rules-text templates:");
                        for (t, n) in &cov.top_inert_templates {
                            println!("  {n:>6}  {t}");
                        }
                    }
                }
            }
            Ok(())
        }
        Cmd::Validate(a) => {
            let db = load_db(&cli.snapshot)?;
            let (deck, _report) = import(&db, a)?;
            let v = mtg_cards::validate::validate(&db, &deck);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                print!("{}", v.to_text());
            }
            let has_warn = v
                .issues
                .iter()
                .any(|i| i.severity == mtg_cards::validate::Severity::Warning);
            if a.strict && (!v.legal || has_warn) {
                std::process::exit(2);
            }
            Ok(())
        }
    }
}

fn cards_update(offline: bool, out: &Option<PathBuf>) -> Result<()> {
    let dir = mtg_cards::data_dir().join("scryfall");
    let oracle = dir.join("oracle-cards.jsonl.gz");
    let rulings = dir.join("rulings.jsonl.gz");
    let mut updated_at = String::from("unknown");
    if !offline {
        let idx = scryfall::net::bulk_index()?;
        for (kind, dest) in [("oracle_cards", &oracle), ("rulings", &rulings)] {
            let b = idx
                .iter()
                .find(|b| b.kind == kind)
                .ok_or_else(|| anyhow::anyhow!("Scryfall bulk index has no '{kind}' entry"))?;
            eprintln!("downloading {kind} ({})", b.updated_at);
            scryfall::net::download(&b.url, dest)?;
            if kind == "oracle_cards" {
                updated_at = b.updated_at.clone();
            }
        }
    } else if !oracle.exists() {
        anyhow::bail!(
            "offline mode: {} not found. Next step: run `mtg cards update` with network access.",
            oracle.display()
        );
    }
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string();
    let snap = scryfall::build_snapshot(
        &oracle,
        rulings.exists().then_some(rulings.as_path()),
        &updated_at,
        &created,
    )?;
    let path = out.clone().unwrap_or_else(mtg_cards::default_snapshot_path);
    eprintln!(
        "snapshot {}: {} cards, {} tokens, {} rulings -> {}",
        snap.snapshot_id,
        snap.cards.len(),
        snap.tokens.len(),
        snap.rulings.len(),
        path.display()
    );
    scryfall::save_snapshot(&snap, &path)?;
    // Keep a copy keyed by snapshot id so old manifests stay reproducible.
    let keyed = mtg_cards::data_dir()
        .join("snapshots")
        .join(format!("{}.json.gz", snap.snapshot_id));
    if !keyed.exists() {
        std::fs::create_dir_all(keyed.parent().unwrap())?;
        std::fs::copy(&path, &keyed)?;
    }
    Ok(())
}
