//! Ironsmith as an engine: goldfish games played by Ironsmith's rules engine (it compiles every
//! card from its Oracle text) through its `goldfish` tool, a greedy pilot over Ironsmith's legal
//! actions. Each game comes back as a JSON line and becomes a game summary.
//!
//! Locating Ironsmith: `MTG_IRONSMITH_HOME` (an Ironsmith checkout with `cargo build --release -p
//! ironsmith-tools --bin goldfish` done and its card registry built) or `../ironsmith`.
use crate::goldfish::{GameSummary, TurnSample};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

pub struct IronsmithInstall {
    pub root: PathBuf,
    pub bin: PathBuf,
}

pub fn locate() -> Option<IronsmithInstall> {
    let root = std::env::var_os("MTG_IRONSMITH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../ironsmith"));
    let bin = root.join("target/release/goldfish");
    (bin.is_file() && root.join("cards.json").is_file()).then(|| IronsmithInstall {
        root: std::fs::canonicalize(&root).unwrap_or(root.clone()),
        bin: std::fs::canonicalize(&bin).unwrap_or(bin),
    })
}

pub fn available() -> bool {
    locate().is_some()
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct GameOut {
    index: usize,
    seed: u64,
    outcome: String,
    kill_turn: Option<u32>,
    first_kill_turn: Option<u32>,
    turns: u32,
    mulligans: u32,
    opening_lands: u32,
    commander_cast_turn: Option<u32>,
    land_drops: Vec<bool>,
    mana_spent: Vec<u32>,
    damage: Vec<i32>,
    casts: BTreeMap<String, u32>,
    plays_by_card: BTreeMap<String, u32>,
    first_cast: BTreeMap<String, u32>,
    lands_by_turn: Vec<u32>,
    failure: Option<String>,
    error: Option<String>,
    cards: Vec<String>,
}

pub struct IronsmithRun {
    pub games: Vec<GameSummary>,
    pub elapsed_secs: f64,
}

/// Play `games` goldfish games, split over `jobs` processes.
#[allow(clippy::too_many_arguments)]
pub fn run(
    inst: &IronsmithInstall,
    commanders: &[String],
    main: &[(String, u32)],
    opponents: usize,
    games: usize,
    seed: u64,
    turn_limit: u32,
    jobs: usize,
) -> anyhow::Result<IronsmithRun> {
    let t0 = std::time::Instant::now();
    let dir = std::env::temp_dir().join(format!("mtg-ironsmith-{}-{seed}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let mut deck = String::new();
    for c in commanders {
        deck.push_str(&format!("C 1 {c}\n"));
    }
    for (c, n) in main {
        deck.push_str(&format!("N {n} {c}\n"));
    }
    let deck_path = dir.join("deck.txt");
    std::fs::write(&deck_path, deck)?;
    let jobs = jobs.clamp(1, games.max(1));
    let per = games.div_ceil(jobs);
    let handles: Vec<_> = (0..jobs)
        .map(|j| {
            let n = per.min(games.saturating_sub(j * per));
            let mut cmd = Command::new(&inst.bin);
            cmd.current_dir(&inst.root)
                .arg(&deck_path)
                .arg(n.to_string())
                .arg(seed.wrapping_add(j as u64).to_string())
                .arg(opponents.to_string())
                .arg(turn_limit.to_string());
            (j, n, std::thread::spawn(move || cmd.output()))
        })
        .collect();
    let mut out = vec![];
    for (j, n, h) in handles {
        if n == 0 {
            continue;
        }
        let o = h
            .join()
            .map_err(|_| anyhow::anyhow!("ironsmith thread panicked"))??;
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            let g: GameOut = serde_json::from_str(line)?;
            if let Some(e) = g.error {
                anyhow::bail!("Ironsmith: {e}: {}", g.cards.join("; "));
            }
            out.push(summary(g, j * per, seed.wrapping_add(j as u64)));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(IronsmithRun {
        games: out,
        elapsed_secs: t0.elapsed().as_secs_f64(),
    })
}

fn summary(g: GameOut, base: usize, seed: u64) -> GameSummary {
    GameSummary {
        index: base + g.index,
        seed,
        outcome: g.outcome,
        kill_turn: g.kill_turn,
        first_kill_turn: g.first_kill_turn,
        turns: g.turns,
        mulligans: g.mulligans,
        opening_lands: g.opening_lands,
        commander_cast_turn: g.commander_cast_turn,
        samples: g
            .lands_by_turn
            .iter()
            .enumerate()
            .map(|(i, &l)| TurnSample {
                turn: i as u32 + 1,
                lands: l,
                ..Default::default()
            })
            .collect(),
        land_drops: g.land_drops,
        mana_spent: g.mana_spent,
        damage: g.damage,
        first_cast: g.first_cast,
        casts: g.casts,
        plays_by_card: g.plays_by_card,
        failure: g.failure,
        final_hash: format!("ironsmith:{}", g.seed),
        ..Default::default()
    }
}
