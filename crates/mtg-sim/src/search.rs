//! Look-ahead search on close calls (pilot layer 2).
//!
//! The heuristic pilot scores its candidate plays. When several candidates score within
//! `margin` of the best, each of them is played out to the end of the game on several
//! determinized copies of the state (the deck's library reshuffled, so the search never sees
//! the real future draws) by the fast heuristic pilot. The candidate with the fastest average
//! kill is chosen. The same play-outs label training data for the learned ranker.
use crate::heuristic::HeuristicPilot;
use crate::pilot::{Choice, Pilot, PilotContext};
use crate::plan::{PlanProfile, SearchSettings};
use crate::ranker::Sample;
use mtg_engine::{Action, GameState, Pending};
use rand::seq::SliceRandom;

pub struct SearchPilot {
    pub inner: HeuristicPilot,
    rollout: HeuristicPilot,
    cfg: SearchSettings,
    seed: u64,
    limit: u32,
    pub searched: usize,
    /// Training mode: search every decision with two or more candidates, and record samples.
    pub search_all: bool,
    pub samples: Vec<Sample>,
}

impl SearchPilot {
    pub fn new(plan: PlanProfile, seed: u64, turn_limit: u32) -> SearchPilot {
        let mut fast = plan.clone();
        fast.search.enabled = false;
        SearchPilot {
            inner: HeuristicPilot::new(fast.clone()),
            rollout: HeuristicPilot::new(fast),
            cfg: plan.search.clone(),
            seed,
            limit: turn_limit,
            searched: 0,
            search_all: false,
            samples: vec![],
        }
    }
}

impl Pilot for SearchPilot {
    fn name(&self) -> &'static str {
        "search"
    }
    fn version(&self) -> &'static str {
        "search-1"
    }
    fn choose(&mut self, ctx: &PilotContext) -> Choice {
        self.inner.choose(ctx)
    }
    fn choose_in(&mut self, st: &GameState, ctx: &PilotContext) -> Choice {
        let c = self.inner.choose(ctx);
        let me = ctx.view.me;
        if me != 0
            || st.turn.active != 0
            || !st.turn.step.is_main()
            || !matches!(st.pending, Pending::Priority { .. })
            || !st.zones.stack.is_empty()
            || self.searched >= self.cfg.max_per_game
        {
            return c;
        }
        let mut scores = self.inner.last_scores.clone();
        if scores.len() < 2 {
            return c;
        }
        scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(&b.0)));
        let top = scores[0].1;
        let mut cands: Vec<usize> = scores
            .iter()
            .filter(|(_, s)| self.search_all || top - s <= self.cfg.margin)
            .map(|x| x.0)
            .take(self.cfg.candidates)
            .collect();
        if !cands.contains(&c.index) && ctx.actions[c.index] != Action::PassPriority {
            cands.push(c.index);
        }
        if self.search_all {
            if let Some(p) = ctx.actions.iter().position(|a| *a == Action::PassPriority) {
                cands.push(p);
            }
        }
        if cands.len() < 2 {
            return c;
        }
        self.searched += 1;
        let mut values = vec![];
        for &i in &cands {
            let mut tot = 0.0;
            for k in 0..self.cfg.determinizations {
                let mut s2 = st.clone();
                let mut rng = mtg_engine::rng::stream_rng(
                    self.seed,
                    &format!("search/{}/{k}", self.searched),
                );
                s2.zones.library[me as usize].shuffle(&mut rng);
                s2.apply_unchecked(me, ctx.actions[i].clone());
                tot += crate::learn::finish(s2, self.rollout.clone(), None, self.limit);
            }
            values.push(tot / self.cfg.determinizations as f64);
        }
        let (bi, bv) = values
            .iter()
            .enumerate()
            .fold((0usize, f64::INFINITY), |acc, (k, v)| {
                if *v < acc.1 {
                    (k, *v)
                } else {
                    acc
                }
            });
        let best = cands[bi];
        if self.search_all {
            let tagf = |d: u32| crate::tagbrain::play_tags(&ctx.defs[d as usize]);
            if let Some(hk) = cands.iter().position(|&i| i == c.index) {
                let fh = crate::ranker::features(ctx.view, ctx.defs, &ctx.actions[c.index], &tagf);
                for (k, &i) in cands.iter().enumerate() {
                    if i == c.index {
                        continue;
                    }
                    let fc = crate::ranker::features(ctx.view, ctx.defs, &ctx.actions[i], &tagf);
                    self.samples.push(Sample {
                        fc,
                        fh: fh.clone(),
                        gain: values[hk] - values[k],
                    });
                }
            }
        }
        if best == c.index {
            return c;
        }
        Choice {
            index: best,
            reason: Some(format!(
                "search: {} play-outs per option; this play averaged a kill on turn {:.1} vs {:.1} for the heuristic's choice",
                self.cfg.determinizations,
                bv,
                values[cands.iter().position(|&i| i == c.index).unwrap_or(0)]
            )),
        }
    }
}

/// Play `games` goldfish games with search on every decision that has two or more candidates
/// and return the ranker training samples.
pub fn collect_samples(
    defs: std::sync::Arc<Vec<mtg_engine::CardDef>>,
    commanders: &[u32],
    library: &[u32],
    plan: &PlanProfile,
    games: usize,
    seed: u64,
) -> Vec<Sample> {
    use rayon::prelude::*;
    let sc = crate::goldfish::GoldfishScenario::default();
    let mut plan = plan.clone();
    plan.use_ranker = false; // label against the plain heuristic
    plan.search = SearchSettings {
        enabled: true,
        margin: 1e9,
        candidates: 4,
        determinizations: 3,
        max_per_game: 25,
    };
    let per: Vec<Vec<Sample>> = (0..games)
        .into_par_iter()
        .map(|g| {
            let s = mtg_engine::rng::derive_seed(seed, &format!("ranker/{g}"));
            let mut pilot = SearchPilot::new(plan.clone(), s, sc.turn_limit);
            pilot.search_all = true;
            crate::goldfish::play_game(
                g,
                s,
                defs.clone(),
                commanders,
                library,
                &sc,
                &mut pilot,
                false,
            );
            pilot.samples
        })
        .collect();
    per.into_iter().flatten().collect()
}

/// Tune a ranker on one deck: search-label `games` games (seeds disjoint from normal runs),
/// train on 80% of the games and keep the ranker only if it beats predicting zero on the
/// other 20%. Returns the ranker and a one-line summary.
pub fn tune_ranker(
    defs: std::sync::Arc<Vec<mtg_engine::CardDef>>,
    commanders: &[u32],
    library: &[u32],
    plan: &PlanProfile,
    games: usize,
    seed: u64,
) -> (Option<crate::ranker::Ranker>, String) {
    let ntr = (games * 4 / 5).max(1);
    let tr = collect_samples(defs.clone(), commanders, library, plan, ntr, seed ^ 0x7a11);
    let te = collect_samples(defs, commanders, library, plan, games - ntr, seed ^ 0x7e57);
    let w = crate::ranker::train(&tr, 12, 0.05, 1.0);
    let (z, _, _) = crate::ranker::evaluate(&Default::default(), &te);
    let (m, acc, n) = crate::ranker::evaluate(&w, &te);
    let summary = format!(
        "deck ranker: {} training / {} held-out decisions; held-out error {m:.3} vs {z:.3} for no change; direction right {:.0}% of {n} clear cases",
        tr.len(),
        te.len(),
        acc * 100.0
    );
    // Margin: the threshold at which following the ranker gained the most turns on held-out data.
    let probe = crate::ranker::Ranker {
        version: String::new(),
        margin: 0.0,
        weights: w.clone(),
        notes: vec![],
    };
    let mut best_t = (0.0f64, f64::INFINITY);
    for t in [0.0, 0.02, 0.05, 0.1, 0.15, 0.2, 0.3] {
        let gain: f64 = te
            .iter()
            .filter(|x| probe.predict_gain(&x.fc, &x.fh) > t)
            .map(|x| x.gain)
            .sum();
        if gain > best_t.0 {
            best_t = (gain, t);
        }
    }
    if m < z * 0.95 && acc > 0.6 && best_t.1.is_finite() {
        let summary = format!(
            "{summary}; margin {:.2} turns (held-out gain {:+.1} turns over {} decisions)",
            best_t.1,
            best_t.0,
            te.len()
        );
        let r = crate::ranker::Ranker {
            version: "deck-ranker-1".into(),
            margin: best_t.1,
            weights: w,
            notes: vec![summary.clone()],
        };
        (Some(r), format!("{summary} -> used"))
    } else {
        (
            None,
            format!("{summary} -> not used (does not beat no change)"),
        )
    }
}
