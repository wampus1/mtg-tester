//! Forge as a second engine: decks with cards our engine can't play run in Forge's headless
//! simulation mode (`forge sim`), and its game logs are parsed into the same game summaries.
//!
//! The deck under test plays against passive opponents (like our goldfish): each opponent's deck
//! is a five-color commander that can't be cast and 99 Wastes, so it never casts, attacks or
//! blocks. Forge's own AI pilots the deck under test.
//!
//! Locating Forge: `MTG_FORGE_HOME` (a Forge source checkout with `forge-gui-desktop` built by
//! Maven) or `.cache/forge/repo`. Build: `mvn -DskipTests -Dcheckstyle.skip -pl
//! forge-gui-desktop -am package`.
use crate::goldfish::{GameSummary, TurnSample};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

pub struct ForgeInstall {
    /// The `forge-gui` directory (Forge reads `res/` from its working directory).
    pub gui_dir: PathBuf,
    pub jar: PathBuf,
}

pub fn locate() -> Option<ForgeInstall> {
    let home = std::env::var_os("MTG_FORGE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".cache/forge/repo"));
    let target = home.join("forge-gui-desktop/target");
    let jar = std::fs::read_dir(&target)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().ends_with("-jar-with-dependencies.jar"))
                .unwrap_or(false)
        })?;
    let gui_dir = home.join("forge-gui");
    gui_dir.join("res").is_dir().then(|| ForgeInstall {
        gui_dir: std::fs::canonicalize(&gui_dir).unwrap_or(gui_dir),
        jar: std::fs::canonicalize(&jar).unwrap_or(jar),
    })
}

/// A deck in Forge's `.dck` format.
pub fn dck(name: &str, commanders: &[String], main: &[(String, u32)]) -> String {
    let mut s = format!("[metadata]\nName={name}\n[Commander]\n");
    for c in commanders {
        s.push_str(&format!("1 {}\n", forge_name(c)));
    }
    s.push_str("[Main]\n");
    for (c, n) in main {
        s.push_str(&format!("{n} {}\n", forge_name(c)));
    }
    s
}

/// Forge names double-faced and split cards by their front face.
fn forge_name(n: &str) -> String {
    n.split(" // ").next().unwrap_or(n).to_string()
}

/// Our goldfish runner (tools/forge/GoldfishSim.java), compiled against the Forge jar on first
/// use. Faster than `forge sim` (passive opponents skip Forge's AI, Forge loads once with card
/// scripts read lazily) and it reports the board at the end of each turn.
const RUNNER_SRC: &str = include_str!("../../../tools/forge/GoldfishSim.java");

/// Compile the runner if needed; `None` when `javac` is unavailable or compilation fails (the
/// backend then falls back to `forge sim`).
fn runner_classes(forge: &ForgeInstall) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    RUNNER_SRC.hash(&mut h);
    forge.jar.hash(&mut h);
    let base = forge
        .gui_dir
        .parent()?
        .join(format!("goldfish-{:016x}", h.finish()));
    let classes = base.join("classes");
    if classes.join("GoldfishSim.class").is_file() {
        return Some(classes);
    }
    std::fs::create_dir_all(&classes).ok()?;
    let src = base.join("GoldfishSim.java");
    std::fs::write(&src, RUNNER_SRC).ok()?;
    let ok = Command::new("javac")
        .arg("-nowarn")
        .arg("-cp")
        .arg(&forge.jar)
        .arg("-d")
        .arg(&classes)
        .arg(&src)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    ok.then_some(classes)
}

const DUMMY: &str = "[metadata]\nName=Dummy\n[Commander]\n1 Sliver Queen\n[Main]\n99 Wastes\n";

pub struct ForgeRun {
    pub games: Vec<GameSummary>,
    /// Games Forge stopped as draws (timeout) or that could not be parsed.
    pub stopped: usize,
    pub elapsed_secs: f64,
    pub stderr_tail: String,
}

/// Play `games` goldfish games of the deck in Forge, split over `jobs` processes.
#[allow(clippy::too_many_arguments)]
pub fn run(
    forge: &ForgeInstall,
    deck_name: &str,
    commanders: &[String],
    main: &[(String, u32)],
    opponents: usize,
    games: usize,
    seed: u64,
    turn_limit: u32,
    jobs: usize,
    starting_life: i32,
) -> anyhow::Result<ForgeRun> {
    let t0 = std::time::Instant::now();
    let dir = std::env::temp_dir().join(format!("mtg-forge-{}-{seed}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("deck.dck"), dck(deck_name, commanders, main))?;
    for i in 0..opponents {
        std::fs::write(
            dir.join(format!("dummy{i}.dck")),
            DUMMY.replace("Dummy", &format!("Dummy{i}")),
        )?;
    }
    std::fs::write(dir.join("dummy.dck"), DUMMY)?;
    let runner = runner_classes(forge);
    let jobs = jobs.clamp(1, games.max(1));
    let per = games.div_ceil(jobs);
    // Seconds before Forge calls a game a draw: generous for a 20-turn goldfish.
    let timeout = 30 + 6 * turn_limit as usize * (1 + opponents);
    let handles: Vec<_> = (0..jobs)
        .map(|j| {
            let n = per.min(games.saturating_sub(j * per));
            let mut cmd = Command::new("java");
            cmd.current_dir(&forge.gui_dir)
                .arg("-Xmx2g")
                .arg("-Dio.netty.tryReflectionSetAccessible=true")
                .arg("-Dfile.encoding=UTF-8");
            if let Some(classes) = &runner {
                // One core per process: with a process per core, extra GC and JIT threads only
                // compete with the games (about 10% faster).
                cmd.arg("-XX:+UseSerialGC")
                    .arg("-XX:ActiveProcessorCount=1");
                // Game k of this job uses seed + j*per + k: each game replays alone.
                let sep = if cfg!(windows) { ";" } else { ":" };
                cmd.arg("-cp")
                    .arg(format!("{}{sep}{}", forge.jar.display(), classes.display()))
                    .arg("GoldfishSim")
                    .arg(dir.join("deck.dck"))
                    .arg(opponents.to_string())
                    .arg(n.to_string())
                    .arg(seed.wrapping_add((j * per) as u64).to_string())
                    .arg(timeout.to_string())
                    .arg(dir.join(format!("user{j}")))
                    .arg(starting_life.to_string());
                return (j, n, std::thread::spawn(move || cmd.output()));
            }
            cmd.arg("-jar")
                .arg(&forge.jar)
                .arg("sim")
                .arg("-D")
                .arg(&dir)
                .arg("-d")
                .arg("deck.dck");
            for i in 0..opponents {
                cmd.arg(format!("dummy{i}.dck"));
            }
            cmd.args(["-f", "commander", "-n", &n.to_string()])
                .args(["-s", &(seed.wrapping_add(j as u64)).to_string()])
                .args(["-c", &timeout.to_string()]);
            (j, n, std::thread::spawn(move || cmd.output()))
        })
        .collect();
    let mut out = ForgeRun {
        games: vec![],
        stopped: 0,
        elapsed_secs: 0.0,
        stderr_tail: String::new(),
    };
    for (j, n, h) in handles {
        if n == 0 {
            continue;
        }
        let o = h
            .join()
            .map_err(|_| anyhow::anyhow!("forge thread panicked"))??;
        let text = String::from_utf8_lossy(&o.stdout);
        let err = String::from_utf8_lossy(&o.stderr);
        out.stderr_tail = err.lines().rev().take(5).collect::<Vec<_>>().join("\n");
        let parsed = parse_log(&text, deck_name, commanders, turn_limit);
        for (k, g) in parsed.into_iter().enumerate() {
            match g {
                Some(mut g) => {
                    g.index = j * per + k;
                    g.seed = if runner.is_some() {
                        seed.wrapping_add((j * per + k) as u64)
                    } else {
                        seed.wrapping_add(j as u64)
                    };
                    out.games.push(g);
                }
                None => out.stopped += 1,
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    out.elapsed_secs = t0.elapsed().as_secs_f64();
    Ok(out)
}

/// Parse Forge's simulation output (one full game log per game, each ending with a
/// "Game Result:" line). The deck under test is "Ai(1)-<deck name>".
pub fn parse_log(
    text: &str,
    deck_name: &str,
    commanders: &[String],
    turn_limit: u32,
) -> Vec<Option<GameSummary>> {
    let me = format!("Ai(1)-{deck_name}");
    let cmdrs: Vec<String> = commanders.iter().map(|c| forge_name(c)).collect();
    let mut games = vec![];
    let mut g = GameSummary::default();
    let mut my_turn = 0u32;
    let mut in_my_turn = false;
    let mut lands = 0u32;
    let mut first_kill_seen = false;
    let mut opp_life: BTreeMap<String, i32> = BTreeMap::new();
    // Snapshots from our runner replace the lands-only samples taken from the log.
    let mut snapped = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Turn: Turn ") {
            if in_my_turn {
                g.samples.push(TurnSample {
                    turn: my_turn,
                    lands,
                    ..Default::default()
                });
            }
            in_my_turn = rest.contains(&format!("({me})"));
            if in_my_turn {
                my_turn += 1;
                g.land_drops.push(false);
                g.mana_spent.push(0);
                g.damage.push(0);
            }
        } else if let Some(rest) = line.strip_prefix("Mulligan: ") {
            if rest.starts_with(&me) && rest.contains("has mulliganed") {
                g.mulligans += 1;
            }
        } else if let Some(rest) = line.strip_prefix("Land: ") {
            if let Some(card) = rest.strip_prefix(&format!("{me} played ")) {
                lands += 1;
                if let Some(d) = g.land_drops.last_mut() {
                    *d = true;
                }
                let name = strip_id(card);
                *g.plays_by_card.entry(name.clone()).or_default() += 1;
                g.first_cast.entry(name).or_insert(my_turn);
            }
        } else if let Some(rest) = line.strip_prefix("Add To Stack: ") {
            if let Some(card) = rest.strip_prefix(&format!("{me} cast ")) {
                let name = strip_id(card.split(" targeting").next().unwrap_or(card));
                if cmdrs.contains(&name) && g.commander_cast_turn.is_none() {
                    g.commander_cast_turn = Some(my_turn);
                }
                *g.casts.entry(name.clone()).or_default() += 1;
                *g.plays_by_card.entry(name.clone()).or_default() += 1;
                g.first_cast.entry(name).or_insert(my_turn);
            }
        } else if let Some(rest) = line.strip_prefix("Life: Life: ") {
            // "Ai(2)-Dummy0 40 > 38"
            if !rest.starts_with(&me) {
                let mut it = rest.rsplitn(4, ' ');
                let after = it.next().and_then(|x| x.parse::<i32>().ok());
                let _gt = it.next();
                let before = it.next().and_then(|x| x.parse::<i32>().ok());
                let who = it.next().unwrap_or("").to_string();
                if let (Some(a), Some(b)) = (after, before) {
                    if in_my_turn && b > a {
                        if let Some(d) = g.damage.last_mut() {
                            *d += b - a;
                        }
                    }
                    opp_life.insert(who, a);
                    if a <= 0 && !first_kill_seen {
                        first_kill_seen = true;
                        g.first_kill_turn = Some(my_turn);
                    }
                }
            }
        } else if let Some(rest) = line.strip_prefix("SNAP: ") {
            // Our runner's board snapshot at the end of one of the deck's turns.
            let mut it = rest.split_whitespace();
            let turn: u32 = it.next().and_then(|t| t.parse().ok()).unwrap_or(0);
            let mut s = TurnSample {
                turn,
                ..Default::default()
            };
            for kv in it {
                if let Some((k, v)) = kv.split_once('=') {
                    let v: i64 = v.parse().unwrap_or(0);
                    match k {
                        "lands" => s.lands = v as u32,
                        "mana" => s.mana = v as u32,
                        "hand" => s.hand = v as u32,
                        "creatures" => s.creatures = v as u32,
                        "power" => s.power = v as i32,
                        "artifacts" => s.artifacts = v as u32,
                        _ => {}
                    }
                }
            }
            if !snapped {
                snapped = true;
                g.samples.clear();
            }
            g.samples.push(s);
        } else if let Some(rest) = line.strip_prefix("Game Result: ") {
            if in_my_turn && !snapped {
                g.samples.push(TurnSample {
                    turn: my_turn,
                    lands,
                    ..Default::default()
                });
            }
            g.turns = my_turn;
            let won = rest.ends_with(&format!("{me} has won!"));
            let draw = rest.contains("ended in a Draw");
            if won && my_turn <= turn_limit {
                g.outcome = "kill".into();
                g.kill_turn = Some(my_turn);
            } else if won || (draw && my_turn > turn_limit) {
                g.outcome = "turn_limit".into();
                g.first_kill_turn = g.first_kill_turn.filter(|&t| t <= turn_limit);
            } else if draw {
                // Forge's clock stopped the game before our turn limit.
                games.push(None);
                reset(
                    &mut g,
                    &mut my_turn,
                    &mut in_my_turn,
                    &mut lands,
                    &mut first_kill_seen,
                    &mut opp_life,
                );
                snapped = false;
                continue;
            } else {
                g.outcome = "loss".into();
            }
            g.final_hash = format!("forge:{}", rest.trim());
            games.push(Some(std::mem::take(&mut g)));
            reset(
                &mut g,
                &mut my_turn,
                &mut in_my_turn,
                &mut lands,
                &mut first_kill_seen,
                &mut opp_life,
            );
            snapped = false;
        }
    }
    games
}

fn reset(
    g: &mut GameSummary,
    my_turn: &mut u32,
    in_my_turn: &mut bool,
    lands: &mut u32,
    first_kill_seen: &mut bool,
    opp_life: &mut BTreeMap<String, i32>,
) {
    *g = GameSummary::default();
    *my_turn = 0;
    *in_my_turn = false;
    *lands = 0;
    *first_kill_seen = false;
    opp_life.clear();
}

/// "Plains (111)" -> "Plains".
fn strip_id(s: &str) -> String {
    let s = s.trim();
    match s.rfind(" (") {
        Some(i)
            if s.ends_with(')') && s[i + 2..s.len() - 1].chars().all(|c| c.is_ascii_digit()) =>
        {
            s[..i].to_string()
        }
        _ => s.to_string(),
    }
}

/// Whether Forge is available (built) on this machine.
pub fn available() -> bool {
    locate().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_forge_game_log() {
        let log = "Mulligan: Ai(1)-Deck has mulliganed down to 6 cards.\n\
Turn: Turn 1 (Ai(2)-Dummy0)\n\
Land: Ai(2)-Dummy0 played Wastes (5)\n\
Turn: Turn 2 (Ai(1)-Deck)\n\
Land: Ai(1)-Deck played Mountain (11)\n\
Add To Stack: Ai(1)-Deck cast Krenko, Mob Boss\n\
Turn: Turn 3 (Ai(2)-Dummy0)\n\
Turn: Turn 4 (Ai(1)-Deck)\n\
Add To Stack: Ai(1)-Deck cast Lightning Bolt targeting Ai(2)-Dummy0\n\
Life: Life: Ai(2)-Dummy0 3 > 0\n\
Game Outcome: Ai(2)-Dummy0 has lost because life total reached 0\n\
\n\
SNAP: 1 lands=1 mana=1 hand=6 creatures=0 power=0 artifacts=0\n\
SNAP: 2 lands=1 mana=2 hand=5 creatures=1 power=3 artifacts=1\n\
Game Result: Game 1 ended in 3049 ms. Ai(1)-Deck has won!\n\
Turn: Turn 1 (Ai(1)-Deck)\n\
Game Result: Game 2 ended in a Draw! Took 120000 ms.\n";
        let g = parse_log(log, "Deck", &["Krenko, Mob Boss".into()], 20);
        assert_eq!(g.len(), 2);
        let a = g[0].as_ref().unwrap();
        assert_eq!(a.outcome, "kill");
        assert_eq!(a.kill_turn, Some(2));
        assert_eq!(a.mulligans, 1);
        assert_eq!(a.commander_cast_turn, Some(1));
        assert_eq!(a.land_drops, vec![true, false]);
        assert_eq!(a.damage, vec![0, 3]);
        assert!(a.casts.contains_key("Lightning Bolt"));
        assert!(a.plays_by_card.contains_key("Mountain"));
        assert_eq!(a.samples.len(), 2, "runner snapshots replace log samples");
        assert_eq!(
            (a.samples[1].mana, a.samples[1].power, a.samples[1].hand),
            (2, 3, 5)
        );
        assert!(g[1].is_none(), "clock draws are left out");
        assert_eq!(strip_id("Plains (111)"), "Plains");
        assert_eq!(forge_name("Fire // Ice"), "Fire");
    }
}
