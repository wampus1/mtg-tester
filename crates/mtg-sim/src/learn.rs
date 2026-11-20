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

/// Tags worth learning about: what a card does, not its mana value, colors or fidelity.
pub fn functional(t: &str) -> bool {
    !(t.starts_with("mv:")
        || t.starts_with("fidelity:")
        || t.starts_with("text:")
        || t.starts_with("forge:hints:color")
        || t.starts_with("forge:has:type")
        || t.starts_with("forge:hints:type")
        || t.starts_with("forge:needs:type")
        || t == "type:legendary")
}

/// Special situations a decision can be in (each has a feature condition for the rule).
pub const CONTEXTS: &[(&str, &str, f64, f64)] = &[
    ("closing", "closing", 1.0, 1.0),
    ("pressure", "pressure", 1.0, 1.0),
    ("behind", "board_diff", -999.0, -5.0),
    ("ahead", "board_diff", 5.0, 999.0),
    ("hand_low", "hand", 0.0, 2.0),
    ("hand_full", "hand", 7.0, 99.0),
    ("flooded", "hand_lands", 3.0, 99.0),
    ("no_creatures", "my_creatures", 0.0, 0.0),
];

fn contexts(f: &BTreeMap<String, f64>) -> Vec<&'static str> {
    CONTEXTS
        .iter()
        .filter(|(_, k, lo, hi)| {
            let v = f.get(*k).copied().unwrap_or(0.0);
            v >= *lo && v <= *hi
        })
        .map(|c| c.0)
        .collect()
}

/// Play the game to the end with `pilot` (and optional disruption); return the kill turn
/// (turn limit + 1 if none, + 5 more if the deck lost).
pub fn finish(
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
            base_plan.use_learned = false;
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
            let mut tag_cache: BTreeMap<u32, std::collections::BTreeSet<String>> = BTreeMap::new();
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
                    // Situation of this decision: game phase, special contexts, my board's tags.
                    let view0 = st.view_for(0);
                    let tagf = |i: u32| -> std::collections::BTreeSet<String> {
                        tag_cache
                            .entry(i)
                            .or_insert_with(|| crate::tagbrain::play_tags(&st.defs[i as usize]))
                            .clone()
                    };
                    let tagf_cell = std::cell::RefCell::new(tagf);
                    let (feats, board) = crate::tagbrain::features(&view0, &st.defs, &|i| {
                        (tagf_cell.borrow_mut())(i)
                    });
                    let phase = crate::phase::assess(&view0, &st.defs).phase.name();
                    let ctxs = contexts(&feats);
                    let board_tags: Vec<&String> = board
                        .iter()
                        .filter(|(k, v)| **v >= 1.0 && !k.starts_with("hand:") && functional(k))
                        .map(|(k, _)| k)
                        .collect();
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
                        let mut tags = (tagf_cell.borrow_mut())(st.obj(card).def);
                        let now = crate::tagspec::situational_tags(
                            &view0,
                            &st.defs,
                            st.obj(card).def,
                            &tags,
                        );
                        tags.extend(now);
                        for t in tags.iter().filter(|t| functional(t)) {
                            stats.entry(format!("{kind}|{t}|all")).or_default().add(adv);
                            stats
                                .entry(format!("{kind}|{t}|phase:{phase}"))
                                .or_default()
                                .add(adv);
                            for c in &ctxs {
                                stats
                                    .entry(format!("{kind}|{t}|ctx:{c}"))
                                    .or_default()
                                    .add(adv);
                            }
                            for bt in &board_tags {
                                if *bt != t {
                                    stats
                                        .entry(format!("{kind}|{t}|board:{bt}"))
                                        .or_default()
                                        .add(adv);
                                }
                            }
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

/// Learned output: situational rules (contexts and board synergies) and per-phase tag values.
pub struct Learned {
    pub kb: KnowledgeBase,
    pub phase: crate::phase::PhaseWeights,
}

/// Turn statistics into learned knowledge.
///
/// - Phase cells (`tag|phase:p`) become per-phase tag values (`learned-phase-weights.json`), used
///   by the pilot's phase adjustment for every card.
/// - Context cells (`tag|ctx:c`) and board cells (`tag|board:b`) become rules, scored by their
///   difference from the tag's overall effect (so they only say what the situation adds).
///
/// A cell is kept when n >= min_n and its 95% interval excludes zero. Values are shrunk toward
/// zero by n / (n + shrink) and clamped.
pub fn to_rules(stats: &BTreeMap<String, Stat>, min_n: u64, scale: f64) -> Learned {
    const SHRINK: f64 = 150.0;
    let mut rules = vec![];
    let mut weights: BTreeMap<String, [f64; 3]> = BTreeMap::new();
    // Correlated tags on the same cards give identical statistics: keep one entry per identical
    // (kind, situation, sample size, mean) so a single lesson is not counted several times.
    // The more specific tag (longer name) is kept.
    let mut entries: Vec<(&String, &Stat)> = stats.iter().collect();
    entries.sort_by(|a, b| {
        let ta = a.0.split('|').nth(1).unwrap_or("").len();
        let tb = b.0.split('|').nth(1).unwrap_or("").len();
        tb.cmp(&ta).then(a.0.cmp(b.0))
    });
    let mut seen: std::collections::BTreeSet<(String, String, u64, i64)> = Default::default();
    for (k, s) in entries {
        if s.n < min_n {
            continue;
        }
        let mut it = k.splitn(3, '|');
        let (kind, tag, cell) = (
            it.next().unwrap(),
            it.next().unwrap_or(""),
            it.next().unwrap_or(""),
        );
        if cell == "all" || cell.is_empty() {
            continue;
        }
        if !seen.insert((
            kind.to_string(),
            cell.to_string(),
            s.n,
            (s.mean() * 1e6).round() as i64,
        )) {
            continue;
        }
        let base = stats.get(&format!("{kind}|{tag}|all"));
        let shrink = s.n as f64 / (s.n as f64 + SHRINK);
        if let Some(p) = cell.strip_prefix("phase:") {
            if kind != "cast" {
                continue;
            }
            let (m, se) = (s.mean(), s.se());
            if m.abs() - 1.96 * se <= 0.0 {
                continue;
            }
            let idx = match p {
                "early" => 0,
                "mid" => 1,
                _ => 2,
            };
            weights.entry(tag.to_string()).or_insert([0.0; 3])[idx] =
                (m * scale * shrink).clamp(-4.0, 4.0);
            continue;
        }
        // Residual over the tag's overall effect.
        let (bm, bse) = base.map(|b| (b.mean(), b.se())).unwrap_or((0.0, 0.0));
        let m = s.mean() - bm;
        let se = (s.se().powi(2) + bse.powi(2)).sqrt();
        if m.abs() - 1.96 * se <= 0.0 {
            continue;
        }
        let score = (m * scale * shrink).clamp(-6.0, 6.0);
        if score.abs() < 0.25 {
            continue;
        }
        let mut when = BTreeMap::new();
        let mut board = BTreeMap::new();
        let situation;
        if let Some(c) = cell.strip_prefix("ctx:") {
            let Some((_, feat, lo, hi)) = CONTEXTS.iter().find(|x| x.0 == c) else {
                continue;
            };
            when.insert(feat.to_string(), (Some(*lo), Some(*hi)));
            situation = format!("when {c}");
        } else if let Some(b) = cell.strip_prefix("board:") {
            board.insert(b.to_string(), (Some(1.0), None));
            situation = format!("with a '{b}' permanent on my battlefield");
        } else {
            continue;
        }
        rules.push(Rule {
            id: format!("learned:{kind}:{tag}:{cell}"),
            applies: vec![kind.to_string()],
            all: vec![tag.to_string()],
            any: vec![],
            none: vec![],
            when,
            board,
            score,
            per: None,
            per_cap: None,
            why: format!(
                "learned from {} counterfactual rollouts: playing a '{tag}' card {situation} changes the kill turn by {:+.2} turns (±{:.2}) beyond its usual effect",
                s.n,
                -m,
                1.96 * se
            ),
            source: "learned".into(),
        });
    }
    Learned {
        kb: KnowledgeBase {
            version: format!("learned-{}", crate::tagbrain::TAG_BRAIN_VERSION),
            rules,
        },
        phase: crate::phase::PhaseWeights {
            version: "learned-phase-1".into(),
            weights,
            closing: BTreeMap::new(),
            pressure: BTreeMap::new(),
        },
    }
}
