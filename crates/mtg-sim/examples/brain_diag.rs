//! Why does (or doesn't) the tag brain change results?
//! brain_diag <snapshot> <games> <oracle_games> <deck>...
//! 1. Flip rate: in games driven by the brain-on pilot, how often would the brain-off pilot have
//!    chosen differently, and on which kinds of cards?
//! 2. Headroom: a rollout pilot (each main-phase option tried K times on reshuffled libraries,
//!    finished by the base pilot; the best average is chosen) vs the base pilot, same seeds.
use mtg_cards::deck::{import_text, ImportOptions, InputFormat};
use mtg_cards::{scryfall, CardDb};
use mtg_engine::{Action, GameState, Pending};
use mtg_sim::heuristic::HeuristicPilot;
use mtg_sim::pilot::{Pilot, PilotContext};
use rand::seq::SliceRandom;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;

fn new_game(
    seed: u64,
    defs: &Arc<Vec<mtg_engine::CardDef>>,
    cmd: &[u32],
    lib: &[u32],
) -> GameState {
    let sc = mtg_sim::goldfish::GoldfishScenario::default();
    GameState::new(
        mtg_sim::goldfish::config(seed, &sc, false),
        defs.clone(),
        mtg_sim::goldfish::setups(cmd, lib, &sc),
    )
}

fn kill_turn(st: &GameState, limit: u32) -> f64 {
    match st.result.as_ref().map(|r| r.outcome.clone()) {
        Some(mtg_engine::GameOutcome::Win { player: 0 }) => st.player(0).turns_taken as f64,
        _ => limit as f64 + 1.0,
    }
}

fn card_of(a: &Action) -> Option<mtg_engine::ObjectId> {
    match a {
        Action::Cast { card, .. } | Action::PlayLand { card, .. } => Some(*card),
        Action::Activate { source, .. } => Some(*source),
        _ => None,
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let db = CardDb::from_snapshot(scryfall::load_snapshot(std::path::Path::new(&a[1])).unwrap());
    mtg_sim::scripts::install_subtypes(&db);
    let games: u64 = a[2].parse().unwrap();
    let oracle_games: u64 = a[3].parse().unwrap();
    let forge = mtg_sim::scripts::default_forge();
    let limit = mtg_sim::goldfish::GoldfishScenario::default().turn_limit;
    for f in &a[4..] {
        let (deck, _) = import_text(
            &db,
            &std::fs::read_to_string(f).unwrap(),
            InputFormat::Auto,
            &ImportOptions::default(),
        )
        .unwrap();
        let mut t = mtg_sim::decks::DefTable::with_forge(forge.clone());
        let l =
            mtg_sim::decks::load_deck(&db, &deck, &mut t, mtg_sim::decks::UnsupportedPolicy::Stub)
                .unwrap();
        let plan =
            mtg_sim::plan::generate(&deck.id, &deck.name, &t.defs, &l.commanders, &l.library);
        let defs = t.freeze();
        let mut off_plan = plan.clone();
        off_plan.tag_brain = false;

        // 1. Flip rate.
        let per: Vec<(u64, u64, BTreeMap<String, u64>)> = (0..games)
            .into_par_iter()
            .map(|g| {
                let mut st = new_game(1000 + g, &defs, &l.commanders, &l.library);
                let mut on = HeuristicPilot::new(plan.clone());
                let mut off = HeuristicPilot::new(off_plan.clone());
                let (mut decisions, mut flips) = (0u64, 0u64);
                let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
                let mut guard = 0;
                while !st.is_over() && guard < 20000 {
                    guard += 1;
                    let p = st.pending.player().unwrap();
                    let acts = st.legal_actions();
                    let view = st.view_for(p);
                    let d2 = st.defs.clone();
                    let ctx = PilotContext {
                        view: &view,
                        defs: &d2,
                        actions: &acts,
                    };
                    let c_on = on.choose(&ctx);
                    if p == 0 && acts.len() > 1 && matches!(st.pending, Pending::Priority { .. }) {
                        let c_off = off.choose(&ctx);
                        decisions += 1;
                        if c_off.index != c_on.index {
                            flips += 1;
                            let tier = |a: &Action| {
                                card_of(a)
                                    .map(|c| format!("{:?}", st.defs[st.obj(c).def as usize].tier))
                                    .unwrap_or("pass".into())
                            };
                            *kinds
                                .entry(format!(
                                    "on:{} vs off:{}",
                                    tier(&acts[c_on.index]),
                                    tier(&acts[c_off.index])
                                ))
                                .or_default() += 1;
                            if std::env::var("DETAIL").is_ok() && g < 3 {
                                let nm = |a: &Action| {
                                    card_of(a).map(|c| st.name(c)).unwrap_or("pass".into())
                                };
                                eprintln!(
                                    "g{g} t{} mana {}: brain {} [{}] | base {} [{}]",
                                    st.player(0).turns_taken,
                                    view.mana_available,
                                    nm(&acts[c_on.index]),
                                    c_on.reason
                                        .clone()
                                        .unwrap_or_default()
                                        .chars()
                                        .take(160)
                                        .collect::<String>(),
                                    nm(&acts[c_off.index]),
                                    c_off
                                        .reason
                                        .clone()
                                        .unwrap_or_default()
                                        .chars()
                                        .take(100)
                                        .collect::<String>()
                                );
                            }
                        }
                    }
                    st.apply_unchecked(p, acts[c_on.index].clone());
                }
                (decisions, flips, kinds)
            })
            .collect();
        let (d, fl): (u64, u64) = per.iter().fold((0, 0), |x, y| (x.0 + y.0, x.1 + y.1));
        let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
        for (_, _, k) in &per {
            for (a, b) in k {
                *kinds.entry(a.clone()).or_default() += b;
            }
        }
        println!(
            "{}: {} priority decisions with a choice, brain changed {} ({:.1}%)",
            f.rsplit('/').next().unwrap(),
            d,
            fl,
            100.0 * fl as f64 / d.max(1) as f64
        );
        let mut kv: Vec<_> = kinds.into_iter().collect();
        kv.sort_by(|a, b| b.1.cmp(&a.1));
        for (k, v) in kv.iter().take(6) {
            println!("    {v:>5}  {k}");
        }

        // 2. Headroom: base pilot vs rollout pilot on the same seeds.
        if oracle_games == 0 {
            continue;
        }
        let res: Vec<(f64, f64)> = (0..oracle_games)
            .into_par_iter()
            .map(|g| {
                let seed = 5000 + g;
                // Base.
                let mut st = new_game(seed, &defs, &l.commanders, &l.library);
                let base = mtg_sim::learn::finish(
                    st.clone(),
                    HeuristicPilot::new(plan.clone()),
                    None,
                    limit,
                );
                // Rollout pilot.
                let mut pilot = HeuristicPilot::new(plan.clone());
                let mut rng = mtg_engine::rng::stream_rng(seed, "oracle");
                let mut guard = 0;
                while !st.is_over() && guard < 20000 {
                    guard += 1;
                    let p = st.pending.player().unwrap();
                    let acts = st.legal_actions();
                    let real: Vec<usize> = acts
                        .iter()
                        .enumerate()
                        .filter(|(_, a)| card_of(a).is_some())
                        .map(|(i, _)| i)
                        .collect();
                    let choice = if p == 0
                        && st.turn.active == 0
                        && st.turn.step.is_main()
                        && matches!(st.pending, Pending::Priority { .. })
                        && !real.is_empty()
                        && st.zones.stack.is_empty()
                    {
                        let mut cands: Vec<usize> = vec![];
                        let mut seen = std::collections::BTreeSet::new();
                        for &i in &real {
                            if seen.insert(card_of(&acts[i])) && cands.len() < 6 {
                                cands.push(i);
                            }
                        }
                        if let Some(pass) = acts.iter().position(|a| *a == Action::PassPriority) {
                            cands.push(pass);
                        }
                        let mut best = (f64::INFINITY, cands[0]);
                        for &i in &cands {
                            let mut tot = 0.0;
                            for k in 0..3 {
                                let mut s2 = st.clone();
                                // Determinize: the future draws are unknown.
                                let mut r2 = mtg_engine::rng::stream_rng(
                                    seed ^ (guard as u64) << 8 ^ k,
                                    "det",
                                );
                                s2.zones.library[0].shuffle(&mut r2);
                                s2.apply_unchecked(0, acts[i].clone());
                                tot += mtg_sim::learn::finish(s2, pilot.clone(), None, limit);
                            }
                            let _ = &mut rng;
                            if tot < best.0 {
                                best = (tot, i);
                            }
                        }
                        best.1
                    } else {
                        let view = st.view_for(p);
                        let d2 = st.defs.clone();
                        pilot
                            .choose(&PilotContext {
                                view: &view,
                                defs: &d2,
                                actions: &acts,
                            })
                            .index
                    };
                    st.apply_unchecked(p, acts[choice].clone());
                }
                (base, kill_turn(&st, limit))
            })
            .collect();
        let n = res.len() as f64;
        let mb = res.iter().map(|x| x.0).sum::<f64>() / n;
        let mo = res.iter().map(|x| x.1).sum::<f64>() / n;
        let diffs: Vec<f64> = res.iter().map(|x| x.1 - x.0).collect();
        let md = diffs.iter().sum::<f64>() / n;
        let sd = (diffs.iter().map(|d| (d - md).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
        println!("    headroom: base pilot {:.2}, rollout pilot {:.2}, diff {:+.2} (±{:.2}) over {} games", mb, mo, md, 1.96 * sd / n.sqrt(), oracle_games);
    }
}
