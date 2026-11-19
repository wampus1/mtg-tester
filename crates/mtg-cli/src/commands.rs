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
    #[command(subcommand)]
    cmd: Cmd,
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
}

#[derive(clap::Args)]
struct ImportArgs {
    input: String,
    /// Commander name(s), overrides detection
    #[arg(long = "commander")]
    commanders: Vec<String>,
    /// Write the resolved deck as JSON to this file
    #[arg(long, short)]
    out: Option<PathBuf>,
    /// Treat warnings as errors (validate)
    #[arg(long)]
    strict: bool,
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
}

pub fn load_db(path: &Option<PathBuf>) -> Result<CardDb> {
    let p = path.clone().unwrap_or_else(mtg_cards::default_snapshot_path);
    if !p.exists() {
        anyhow::bail!("card data snapshot not found at {}. Next step: run `mtg cards update`.", p.display());
    }
    Ok(CardDb::from_snapshot(scryfall::load_snapshot(&p)?))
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
    let name = Path::new(input).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "deck".into());
    Ok((name, text))
}

pub fn import(db: &CardDb, a: &ImportArgs) -> Result<(mtg_cards::Deck, mtg_cards::deck::ResolutionReport)> {
    let (name, text) = read_deck_input(&a.input)?;
    let fmt = if a.input.ends_with(".dek") { InputFormat::MtgoDek } else if a.input.ends_with(".csv") { InputFormat::Csv } else { InputFormat::Auto };
    import_text(db, &text, fmt, &ImportOptions { commanders: a.commanders.clone(), deck_name: Some(name), source: Some(a.input.clone()) })
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    match &cli.cmd {
        Cmd::Cards { cmd } => match cmd {
            CardsCmd::Update { offline } => cards_update(*offline, &cli.snapshot),
            CardsCmd::Info => {
                let db = load_db(&cli.snapshot)?;
                println!("snapshot {} ({} cards, Scryfall data from {})", db.snapshot_id, db.len(), db.source_updated_at);
                Ok(())
            }
            CardsCmd::Show { name } => {
                let db = load_db(&cli.snapshot)?;
                let r = db.resolve(name).ok_or_else(|| anyhow::anyhow!("no card matches '{name}'"))?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&*r.card)?);
                } else {
                    let c = &r.card;
                    println!("{}  {}", c.name, c.faces[0].mana_cost);
                    for f in &c.faces {
                        println!("  [{}] {}\n  {}", f.name, f.type_line_raw, f.oracle_text.replace('\n', "\n  "));
                    }
                    println!("  identity {}  tags: {}", c.color_identity, mtg_cards::tags::derive_tags(c).into_iter().collect::<Vec<_>>().join(", "));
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
                println!("{}", serde_json::to_string_pretty(&serde_json::json!({"deck": deck, "report": report}))?);
            } else {
                print!("{}", report.to_text());
                println!("Deck '{}' id {}: {} commander(s), {} main deck cards, {} unresolved", deck.name, deck.id, deck.commanders.len(), deck.main_count(), deck.unresolved.len());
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
            let has_warn = v.issues.iter().any(|i| i.severity == mtg_cards::validate::Severity::Warning);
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
            let b = idx.iter().find(|b| b.kind == kind).ok_or_else(|| anyhow::anyhow!("Scryfall bulk index has no '{kind}' entry"))?;
            eprintln!("downloading {kind} ({})", b.updated_at);
            scryfall::net::download(&b.url, dest)?;
            if kind == "oracle_cards" {
                updated_at = b.updated_at.clone();
            }
        }
    } else if !oracle.exists() {
        anyhow::bail!("offline mode: {} not found. Next step: run `mtg cards update` with network access.", oracle.display());
    }
    let created = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0).to_string();
    let snap = scryfall::build_snapshot(&oracle, rulings.exists().then_some(rulings.as_path()), &updated_at, &created)?;
    let path = out.clone().unwrap_or_else(mtg_cards::default_snapshot_path);
    eprintln!("snapshot {}: {} cards, {} tokens, {} rulings -> {}", snap.snapshot_id, snap.cards.len(), snap.tokens.len(), snap.rulings.len(), path.display());
    scryfall::save_snapshot(&snap, &path)?;
    // Keep a copy keyed by snapshot id so old manifests stay reproducible.
    let keyed = mtg_cards::data_dir().join("snapshots").join(format!("{}.json.gz", snap.snapshot_id));
    if !keyed.exists() {
        std::fs::create_dir_all(keyed.parent().unwrap())?;
        std::fs::copy(&path, &keyed)?;
    }
    Ok(())
}
