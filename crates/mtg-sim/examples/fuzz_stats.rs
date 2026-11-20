//! Run many random-action games with invariant checks and print outcome statistics.
use mtg_cards::{scryfall, CardDb};
use mtg_engine::events::EventKind;
use mtg_engine::{GameConfig, GameOutcome, PlayerKind, PlayerSetup};
use mtg_sim::decks::{load_deck, random_deck, DefTable, UnsupportedPolicy};
use mtg_sim::pilot::{Pilot, RandomPilot};
use mtg_sim::runner::{play, RunOptions};
use rand::SeedableRng;
use rayon::prelude::*;
use std::collections::BTreeMap;

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "fixtures/cards-mini.json.gz".into());
    let games: u64 = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(2000);
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&path)).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let forge = if std::env::var("FORGE").is_ok() {
        mtg_sim::scripts::default_forge()
    } else {
        None
    };
    eprintln!(
        "script set: {}",
        mtg_sim::scripts::script_set_id(forge.as_deref())
    );
    let t0 = std::time::Instant::now();
    let recs: Vec<_> = (0..games)
        .into_par_iter()
        .map(|seed| {
            let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(seed);
            let n_active = 1 + (seed % 4) as usize;
            let n_dummy = if n_active == 1 { 1 } else { 0 };
            let mut table = DefTable::with_forge(forge.clone());
            let mut setups = vec![];
            for i in 0..n_active {
                let d = random_deck(&db, &mut rng);
                let l = load_deck(&db, &d, &mut table, UnsupportedPolicy::Stub).unwrap();
                setups.push(PlayerSetup {
                    name: format!("P{i}"),
                    kind: PlayerKind::Active,
                    commanders: l.commanders,
                    library: l.library,
                });
            }
            for i in 0..n_dummy {
                setups.push(PlayerSetup {
                    name: format!("D{i}"),
                    kind: PlayerKind::Dummy,
                    commanders: vec![],
                    library: vec![],
                });
            }
            let n = setups.len();
            let config = GameConfig {
                seed,
                max_turns: 40,
                randomize_seats: true,
                ..Default::default()
            };
            let mut pilots: Vec<Box<dyn Pilot>> = (0..n)
                .map(|i| Box::new(RandomPilot::new(seed * 7 + i as u64)) as Box<dyn Pilot>)
                .collect();
            play(
                config,
                table.freeze(),
                setups,
                &mut pilots,
                &RunOptions {
                    check_invariants: std::env::var("CHECK").map(|v| v != "0").unwrap_or(true),
                },
            )
        })
        .collect();
    let dt = t0.elapsed();
    let mut outcomes: BTreeMap<String, u32> = BTreeMap::new();
    let mut ev: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut loss_reasons: BTreeMap<String, u32> = BTreeMap::new();
    let mut violations = 0;
    let mut actions = 0;
    for r in &recs {
        actions += r.actions;
        violations += r.invariant_violations.len();
        if matches!(&r.result.outcome, GameOutcome::Draw { reason } if reason.contains("cap")) {
            let tail: Vec<String> = r
                .action_log
                .iter()
                .rev()
                .take(6)
                .map(|(p, a)| format!("{p}:{a:?}"))
                .collect();
            let acts: Vec<String> = r
                .events
                .iter()
                .rev()
                .filter_map(|e| {
                    if let EventKind::AbilityActivated { name, ability, .. } = &e.kind {
                        Some(format!("{name}: {ability}"))
                    } else {
                        None
                    }
                })
                .take(3)
                .collect();
            eprintln!(
                "cap seed {}: last actions {:?}; last abilities {:?}",
                r.seed, tail, acts
            );
        }
        if !r.invariant_violations.is_empty() {
            eprintln!(
                "seed {}: {:?}",
                r.seed,
                &r.invariant_violations[..r.invariant_violations.len().min(3)]
            );
        }
        let k = match &r.result.outcome {
            GameOutcome::Win { .. } => "win".to_string(),
            GameOutcome::Draw { reason } => {
                format!("draw: {}", reason.split(" (").next().unwrap_or(""))
            }
        };
        *outcomes.entry(k).or_default() += 1;
        for e in &r.events {
            let name = match &e.kind {
                EventKind::LandPlayed { .. } => "land_played",
                EventKind::SpellCast { .. } => "spell_cast",
                EventKind::Attack { .. } => "attack",
                EventKind::Block { .. } => "block",
                EventKind::Damage { combat: true, .. } => "combat_damage",
                EventKind::Sba { .. } => "sba",
                EventKind::CommanderDamage { .. } => "commander_damage",
                EventKind::Attach { .. } => "attach",
                EventKind::Mulligan { .. } => "mulligan",
                EventKind::Discard { .. } => "discard",
                EventKind::PlayerLost { reason, .. } => {
                    *loss_reasons
                        .entry(reason.split(" from").next().unwrap_or("").to_string())
                        .or_default() += 1;
                    "player_lost"
                }
                _ => continue,
            };
            *ev.entry(name).or_default() += 1;
        }
    }
    println!("{} games in {:.2?} ({:.0} games/s with invariant checks), {} actions, {} invariant violations", games, dt, games as f64 / dt.as_secs_f64(), actions, violations);
    println!("outcomes: {outcomes:?}");
    println!("events: {ev:?}");
    println!("loss reasons: {loss_reasons:?}");
}
