//! Property tests: random legal decks, random legal actions, invariants after every action,
//! determinism (replay equals original), snapshot/restore equivalence.
use mtg_cards::{scryfall, CardDb};
use mtg_engine::{GameConfig, PlayerKind, PlayerSetup};
use mtg_sim::decks::{load_deck, random_deck, DefTable, UnsupportedPolicy};
use mtg_sim::pilot::{Pilot, RandomPilot};
use mtg_sim::runner::{play, replay, RunOptions};
use rand::SeedableRng;
use std::path::Path;

fn db() -> CardDb {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/cards-mini.json.gz");
    CardDb::from_snapshot(scryfall::load_snapshot(&p).unwrap())
}

fn setup_game(
    db: &CardDb,
    seed: u64,
    n_active: usize,
    n_dummy: usize,
) -> (
    GameConfig,
    std::sync::Arc<Vec<mtg_engine::CardDef>>,
    Vec<PlayerSetup>,
) {
    let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(seed);
    let mut table = DefTable::default();
    let mut setups = vec![];
    for i in 0..n_active {
        let d = random_deck(db, &mut rng);
        let l = load_deck(db, &d, &mut table, UnsupportedPolicy::Stub).unwrap();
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
    let config = GameConfig {
        seed,
        max_turns: 25,
        record_events: true,
        randomize_seats: true,
        ..Default::default()
    };
    (config, table.freeze(), setups)
}

fn pilots(seed: u64, n: usize) -> Vec<Box<dyn Pilot>> {
    (0..n)
        .map(|i| {
            Box::new(RandomPilot::new(
                seed.wrapping_mul(31).wrapping_add(i as u64),
            )) as Box<dyn Pilot>
        })
        .collect()
}

#[test]
fn random_games_keep_invariants() {
    let db = db();
    let games: u64 = std::env::var("FUZZ_GAMES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);
    let mut total_actions = 0;
    for seed in 0..games {
        let n_active = 1 + (seed % 4) as usize;
        let n_dummy = if n_active == 1 {
            1 + (seed % 3) as usize
        } else {
            (seed % 2) as usize
        };
        let (config, defs, setups) = setup_game(&db, seed, n_active, n_dummy);
        let n = setups.len();
        let rec = play(
            config,
            defs,
            setups,
            &mut pilots(seed, n),
            &RunOptions {
                check_invariants: true,
            },
        );
        total_actions += rec.actions;
        assert!(
            rec.invariant_violations.is_empty(),
            "seed {seed}: {:#?}",
            rec.invariant_violations
        );
    }
    assert!(total_actions > 1000);
}

#[test]
fn replay_is_deterministic() {
    let db = db();
    for seed in 100..110 {
        let (config, defs, setups) = setup_game(&db, seed, 3, 0);
        let rec = play(
            config.clone(),
            defs.clone(),
            setups.clone(),
            &mut pilots(seed, 3),
            &RunOptions {
                check_invariants: false,
            },
        );
        let rec2 = play(
            config.clone(),
            defs.clone(),
            setups.clone(),
            &mut pilots(seed, 3),
            &RunOptions {
                check_invariants: false,
            },
        );
        assert_eq!(
            rec.final_hash, rec2.final_hash,
            "same seed and pilots must give identical games"
        );
        assert_eq!(
            serde_json::to_string(&rec.events).unwrap(),
            serde_json::to_string(&rec2.events).unwrap(),
            "event logs must be byte-identical"
        );
        let st = replay(config, defs, setups, &rec.action_log);
        assert_eq!(
            st.state_hash(),
            rec.final_hash,
            "replay from action log must reproduce the game"
        );
    }
}

#[test]
fn snapshot_restore_equivalence() {
    let db = db();
    let (config, defs, setups) = setup_game(&db, 7, 2, 1);
    let mut st = mtg_engine::GameState::new(config, defs.clone(), setups);
    let mut p = pilots(7, 3);
    let mut steps = 0;
    while !st.is_over() && steps < 400 {
        steps += 1;
        if steps % 37 == 0 {
            let snap = st.snapshot();
            let mut restored = mtg_engine::GameState::restore(&snap, defs.clone()).unwrap();
            assert_eq!(restored.state_hash(), st.state_hash());
            // Both continue identically under the same action.
            let a = st.legal_actions()[0].clone();
            let who = st.pending.player().unwrap();
            let mut st2 = st.clone();
            st2.apply_unchecked(who, a.clone());
            restored.apply_unchecked(who, a);
            assert_eq!(restored.state_hash(), st2.state_hash());
        }
        let who = st.pending.player().unwrap();
        let acts = st.legal_actions();
        let view = st.view_for(who);
        let gd = st.defs.clone();
        let c = p[who as usize].choose(&mtg_sim::pilot::PilotContext {
            view: &view,
            defs: &gd,
            actions: &acts,
        });
        st.apply_unchecked(who, acts[c.index].clone());
    }
}
