//! Time individual pod games and report battlefield size: pod_probe <snapshot> <games> <deck>...
use mtg_cards::deck::{import_text, ImportOptions, InputFormat};
use mtg_cards::{scryfall, CardDb};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let games: usize = a[2].parse().unwrap();
    let mut table = mtg_sim::decks::DefTable::with_forge(mtg_sim::scripts::default_forge());
    let mut setups = vec![];
    let mut plans = vec![];
    for (i, f) in a[3..].iter().enumerate() {
        let (d, _) = import_text(
            &db,
            &std::fs::read_to_string(f).unwrap(),
            InputFormat::Auto,
            &ImportOptions::default(),
        )
        .unwrap();
        let l =
            mtg_sim::decks::load_deck(&db, &d, &mut table, mtg_sim::decks::UnsupportedPolicy::Stub)
                .unwrap();
        plans.push(mtg_sim::plan::generate(
            &d.id,
            &d.name,
            &table.defs,
            &l.commanders,
            &l.library,
        ));
        setups.push(mtg_engine::PlayerSetup {
            name: format!("P{i}"),
            kind: mtg_engine::PlayerKind::Active,
            commanders: l.commanders,
            library: l.library,
        });
    }
    let defs = table.freeze();
    for g in 0..games {
        let t0 = std::time::Instant::now();
        let mut pilots: Vec<Box<dyn mtg_sim::pilot::Pilot>> = plans
            .iter()
            .map(|p| {
                Box::new(mtg_sim::heuristic::HeuristicPilot::new(p.clone()))
                    as Box<dyn mtg_sim::pilot::Pilot>
            })
            .collect();
        let mut st = mtg_engine::GameState::new(
            mtg_engine::GameConfig {
                seed: g as u64,
                max_turns: 60,
                randomize_seats: true,
                record_events: false,
                ..Default::default()
            },
            defs.clone(),
            setups.clone(),
        );
        let mut maxbf = 0;
        while !st.is_over() {
            let p = st.pending.player().unwrap();
            let acts = st.legal_actions();
            let v = st.view_for(p);
            let gd = st.defs.clone();
            let c = pilots[p as usize].choose(&mtg_sim::pilot::PilotContext {
                view: &v,
                defs: &gd,
                actions: &acts,
            });
            st.apply_unchecked(p, acts[c.index].clone());
            maxbf = maxbf.max(st.zones.battlefield.len());
            if t0.elapsed().as_secs() > 20 {
                break;
            }
        }
        println!(
            "game {g}: {:.2}s, {} actions, turn {}, max battlefield {}, result {:?}",
            t0.elapsed().as_secs_f64(),
            st.total_actions,
            st.turn.number,
            maxbf,
            st.result.as_ref().map(|r| &r.outcome)
        );
    }
}
