//! Forge translator: known translations, parser/Forge cross-check on the fixture pool, and
//! random games with Forge-derived scripts keeping invariants.
use mtg_cards::{scryfall, CardDb};
use mtg_engine::behavior::{ManaProd, Tier};
use mtg_engine::script::{Effect, TriggerEvent};
use mtg_sim::scripts::{best_def, CrossCheck, ForgeIndex};
use std::path::Path;

fn load() -> (CardDb, ForgeIndex) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let db =
        CardDb::from_snapshot(scryfall::load_snapshot(&root.join("cards-mini.json.gz")).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let idx = ForgeIndex::load(&root.join("forge-mini.json.gz")).unwrap();
    (db, idx)
}

fn forge_def(db: &CardDb, idx: &ForgeIndex, name: &str) -> mtg_engine::CardDef {
    let c = db
        .get(name)
        .unwrap_or_else(|| panic!("{name} not in fixture"));
    mtg_engine::forge::translate(&c, &idx.cards[&c.faces[0].name]).unwrap()
}

#[test]
fn known_translations() {
    let (db, idx) = load();
    let sol = forge_def(&db, &idx, "Sol Ring");
    assert_eq!(sol.tier, Tier::A);
    assert!(matches!(&sol.front().mana_abilities[0].prod, ManaProd::Fixed(v) if v.len() == 2));
    let sai = forge_def(&db, &idx, "Sai, Master Thopterist");
    let t = &sai.front().triggers[0];
    assert!(
        matches!(&t.event, TriggerEvent::YouCast(s) if s.any_type == vec![mtg_cards::CardType::Artifact])
    );
    assert!(
        matches!(&t.effects[0], Effect::CreateToken { token, .. } if token.name == "Thopter" && token.keywords.contains(&mtg_engine::behavior::Keyword::Flying))
    );
    let urza = forge_def(&db, &idx, "Urza, Lord High Artificer");
    assert!(
        urza.front()
            .mana_abilities
            .iter()
            .any(|m| m.tap_others.is_some()),
        "tap an untapped artifact: add U"
    );
    assert!(urza
        .front()
        .triggers
        .iter()
        .any(|t| t.event == TriggerEvent::EntersSelf));
    let bone = forge_def(&db, &idx, "Bonesplitter");
    assert_eq!(bone.tier, Tier::A, "{:?}", bone.front().lines);
}

/// Where both compilers produce exact scripts they must agree; a disagreement means one of
/// them is wrong (both have produced real bugs that this test caught).
#[test]
fn parser_and_forge_agree_on_fixture_pool() {
    let (db, idx) = load();
    let mut agree = 0;
    let mut bad = vec![];
    for c in db.cards() {
        match best_def(c, Some(&idx)).1 {
            CrossCheck::Agree => agree += 1,
            CrossCheck::Disagree(d) => bad.push(format!("{}: {d}", c.name)),
            _ => {}
        }
    }
    assert!(agree > 50, "expected many cross-checked cards, got {agree}");
    assert!(bad.is_empty(), "disagreements: {bad:#?}");
}

#[test]
fn random_games_with_forge_scripts_keep_invariants() {
    use mtg_engine::{GameConfig, PlayerKind, PlayerSetup};
    use mtg_sim::decks::{load_deck, random_deck, DefTable, UnsupportedPolicy};
    use mtg_sim::pilot::{Pilot, RandomPilot};
    use rand::SeedableRng;
    let (db, idx) = load();
    let idx = std::sync::Arc::new(idx);
    for seed in 0..40u64 {
        let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(seed + 1000);
        let mut table = DefTable::with_forge(Some(idx.clone()));
        let mut setups = vec![];
        for i in 0..2 {
            let l = load_deck(
                &db,
                &random_deck(&db, &mut rng),
                &mut table,
                UnsupportedPolicy::Stub,
            )
            .unwrap();
            setups.push(PlayerSetup {
                name: format!("P{i}"),
                kind: PlayerKind::Active,
                commanders: l.commanders,
                library: l.library,
            });
        }
        let mut pilots: Vec<Box<dyn Pilot>> = (0..2)
            .map(|i| Box::new(RandomPilot::new(seed * 3 + i)) as Box<dyn Pilot>)
            .collect();
        let rec = mtg_sim::runner::play(
            GameConfig {
                seed,
                max_turns: 25,
                ..Default::default()
            },
            table.freeze(),
            setups,
            &mut pilots,
            &mtg_sim::runner::RunOptions {
                check_invariants: true,
            },
        );
        assert!(
            rec.invariant_violations.is_empty(),
            "seed {seed}: {:?}",
            rec.invariant_violations
        );
    }
}
