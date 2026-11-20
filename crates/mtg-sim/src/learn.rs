//! Learning tag weights from counterfactual rollouts (tag brain, learned layer).
//!
//! At sampled decisions the game state is cloned, each of the top candidate plays (and passing)
//! is applied, and every branch is played to the end with the base pilot. Because the clone
//! carries the engine's random streams, all branches see the same future draws (common random
//! numbers). The kill-turn difference of each branch from the branch average is credited to the
//! tags of the card played, per turn range. Significant results become `source: learned` rules.
use crate::goldfish::GoldfishScenario;
use crate::heuristic::HeuristicPilot;
use crate::pilot::{Pilot, PilotContext};
use crate::plan::PlanProfile;
use crate::tagbrain::{KnowledgeBase, Rule};
use mtg_engine::{Action, GameState, Pending, Step};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Stat {
    pub n: u64,
    pub sum: f64,
    pub sumsq: f64,
}

impl Stat {
    fn add(&mut self, x: f64) {
        self.n += 1;
        self.sum += x;
        self.sumsq += x * x;
    }
    fn merge(&mut self, o: &Stat) {
        self.n += o.n;
        self.sum += o.sum;
        self.sumsq += o.sumsq;
    }
    pub fn mean(&self) -> f64 {
        self.sum / self.n.max(1) as f64
    }
    pub fn se(&self) -> f64 {
        if self.n < 2 {
            return f64::INFINITY;
        }
        let m = self.mean();
        let var =
            (self.sumsq / self.n as f64 - m * m).max(0.0) * self.n as f64 / (self.n - 1) as f64;
        (var / self.n as f64).sqrt()
    }
}

fn bucket(turn: u32) -> (&'static str, f64, f64) {
    match turn {
        0..=3 => ("t1-3", 1.0, 3.0),
        4..=6 => ("t4-6", 4.0, 6.0),
        7..=10 => ("t7-10", 7.0, 10.0),
        _ => ("t11+", 11.0, 99.0),
    }
}

/// Play the game to the end with `pilot` (and optional disruption); return the kill turn
/// (turn limit + 1 if none, + 5 more if the deck lost).
fn finish(
    mut st: GameState,
    mut pilot: HeuristicPilot,
    mut dis: Option<crate::opponents::Disruptor>,
    limit: u32,
) -> f64 {
    let mut guard = 0;
    while !st.is_over() && guard < 20_000 {
        guard += 1;
        if let Some(d) = dis.as_mut() {
            d.act(&mut st);
            if st.is_over() {
                break;
            }
        }
        let p = st.pending.player().unwrap();
        let acts = st.legal_actions();
        let view = st.view_for(p);
        let defs = st.defs.clone();
        let c = pilot.choose(&PilotContext {
            view: &view,
            defs: &defs,
            actions: &acts,
        });
        st.apply_unchecked(p, acts[c.index].clone());
    }
    match &st.result.as_ref().map(|r| r.outcome.clone()) {
        Some(mtg_engine::GameOutcome::Win { player: 0 }) => st.player(0).turns_taken as f64,
        Some(mtg_engine::GameOutcome::Win { .. }) => limit as f64 + 6.0,
        _ => limit as f64 + 1.0,
    }
}

pub struct LearnConfig {
    pub games_per_deck: usize,
    pub sample_rate: f64,
    pub candidates: usize,
    pub seed: u64,
    pub scenario: GoldfishScenario,
}

/// Collect tag statistics for one deck.
pub fn learn_deck(
    defs: Arc<Vec<mtg_engine::CardDef>>,
    commanders: &[u32],
    library: &[u32],
    plan: &PlanProfile,
    cfg: &LearnConfig,
) -> BTreeMap<String, Stat> {
    let per_game: Vec<BTreeMap<String, Stat>> = (0..cfg.games_per_deck)
        .into_par_iter()
        .map(|g| {
            let seed = mtg_engine::rng::derive_seed(cfg.seed, &format!("learn/{g}"));
            let mut stats: BTreeMap<String, Stat> = BTreeMap::new();
            let mut base_plan = plan.clone();
            base_plan.tag_brain = false;
            let mut pilot = HeuristicPilot::new(base_plan);
            let mut dis = cfg
                .scenario
                .disruption
                .clone()
                .map(|m| crate::opponents::Disruptor::new(m, seed));
            let mut st = GameState::new(
                crate::goldfish::config(seed, &cfg.scenario, false),
                defs.clone(),
                crate::goldfish::setups(commanders, library, &cfg.scenario),
            );
            let mut rng = mtg_engine::rng::stream_rng(seed, "learn-sampling");
            let mut guard = 0;
            while !st.is_over() && guard < 20_000 {
                guard += 1;
                if let Some(d) = dis.as_mut() {
                    d.act(&mut st);
                    if st.is_over() {
                        break;
                    }
                }
                let p = st.pending.player().unwrap();
                let acts = st.legal_actions();
                // Sample main-phase decisions of the deck under test with at least one real play.
                let sample = p == 0
                    && st.turn.active == 0
                    && st.turn.step.is_main()
                    && matches!(st.pending, Pending::Priority { .. })
                    && st.zones.stack.is_empty()
                    && rand::Rng::gen_bool(&mut rng, cfg.sample_rate);
                let plays: Vec<usize> = acts
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| matches!(a, Action::Cast { .. } | Action::Activate { .. }))
                    .map(|(i, _)| i)
                    .collect();
                if sample && !plays.is_empty() {
                    // Candidates: up to K plays (one per distinct card, in action order) + pass.
                    let mut seen = std::collections::BTreeSet::new();
                    let mut cands: Vec<usize> = vec![];
                    for &i in &plays {
                        let card = match &acts[i] {
                            Action::Cast { card, .. } => *card,
                            Action::Activate { source, .. } => *source,
                            _ => continue,
                        };
                        if seen.insert(card) {
                            cands.push(i);
                        }
                        if cands.len() >= cfg.candidates {
                            break;
                        }
                    }
                    let pass = acts.iter().position(|a| *a == Action::PassPriority);
                    let mut outcomes: Vec<(Option<usize>, f64)> = vec![];
                    let mut branches: Vec<Option<usize>> = cands.iter().map(|&i| Some(i)).collect();
                    if pass.is_some() {
                        branches.push(None);
                    }
                    for i in branches {
                        let mut s2 = st.clone();
                        let a = match i {
                            Some(i) => acts[i].clone(),
                            None => Action::PassPriority,
                        };
                        s2.apply_unchecked(0, a);
                        outcomes.push((
                            i,
                            finish(s2, pilot.clone(), dis.clone(), cfg.scenario.turn_limit),
                        ));
                    }
                    let mean = outcomes.iter().map(|o| o.1).sum::<f64>() / outcomes.len() as f64;
                    let turn = st.player(0).turns_taken;
                    let (b, _, _) = bucket(turn);
                    for (i, kt) in &outcomes {
                        let Some(i) = i else { continue };
                        let card = match &acts[*i] {
                            Action::Cast { card, .. } => *card,
                            Action::Activate { source, .. } => *source,
                            _ => continue,
                        };
                        let kind = if matches!(acts[*i], Action::Cast { .. }) {
                            "cast"
                        } else {
                            "activate"
                        };
                        // Advantage in turns: positive = this play made the kill faster.
                        let adv = mean - kt;
                        for t in crate::tagbrain::play_tags(&st.defs[st.obj(card).def as usize]) {
                            if t.starts_with("mv:") || t.starts_with("fidelity:") {
                                continue;
                            }
                            stats.entry(format!("{kind}|{t}|{b}")).or_default().add(adv);
                        }
                    }
                }
                let view = st.view_for(p);
                let defs2 = st.defs.clone();
                let c = pilot.choose(&PilotContext {
                    view: &view,
                    defs: &defs2,
                    actions: &acts,
                });
                st.apply_unchecked(p, acts[c.index].clone());
                let _ = Step::Main1;
            }
            stats
        })
        .collect();
    let mut all: BTreeMap<String, Stat> = BTreeMap::new();
    for m in per_game {
        for (k, v) in m {
            all.entry(k).or_default().merge(&v);
        }
    }
    all
}

/// Turn statistics into learned rules: keep entries with n >= min_n whose 95% interval excludes 0.
pub fn to_rules(stats: &BTreeMap<String, Stat>, min_n: u64, scale: f64) -> KnowledgeBase {
    let mut rules = vec![];
    for (k, s) in stats {
        if s.n < min_n {
            continue;
        }
        let m = s.mean();
        let se = s.se();
        if (m.abs() - 1.96 * se) <= 0.0 {
            continue;
        }
        let mut it = k.split('|');
        let (kind, tag, b) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
        let (lo, hi) = match b {
            "t1-3" => (1.0, 3.0),
            "t4-6" => (4.0, 6.0),
            "t7-10" => (7.0, 10.0),
            _ => (11.0, 99.0),
        };
        let score = (m * scale).clamp(-6.0, 6.0);
        let mut when = BTreeMap::new();
        when.insert("turn".to_string(), (Some(lo), Some(hi)));
        rules.push(Rule {
            id: format!("learned:{kind}:{tag}:{b}"),
            applies: vec![kind.to_string()],
            all: vec![tag.to_string()],
            any: vec![],
            none: vec![],
            when,
            board: BTreeMap::new(),
            score,
            per: None,
            per_cap: None,
            why: format!("learned from {} counterfactual rollouts: playing a '{tag}' card now changes the kill turn by {:+.2} turns (±{:.2}) vs. the alternatives", s.n, -m, 1.96 * se),
            source: "learned".into(),
        });
    }
    KnowledgeBase {
        version: format!("learned-{}", crate::tagbrain::TAG_BRAIN_VERSION),
        rules,
    }
}
