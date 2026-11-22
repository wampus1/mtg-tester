//! Heuristic pilot v1 ("rules of thumb", spec 7.3 layer 1). Deck-agnostic: it reads the Plan
//! Profile, card definitions and tags, never card names in code.
use crate::pilot::{Choice, Pilot, PilotContext};
use crate::plan::PlanProfile;
use mtg_cards::CardType;
use mtg_engine::behavior::{ActivatedDef, CardDef, ManaProd};
use mtg_engine::script::{Effect, ObjRef, PlayerRef, Who};
use mtg_engine::view::{InfoSetView, ObjectView};
use mtg_engine::{Action, AttackTarget, Pending, PlayerId, Step, Target, Zone};
use std::collections::BTreeMap;

/// Rough value of a mode's effects for choosing among modes (deck-agnostic).
fn mode_value(effs: &[Effect]) -> i32 {
    let mut v = 0;
    for e in effs {
        v += match e {
            Effect::Draw { .. } => 3,
            Effect::CreateToken { .. } | Effect::CopyToken { .. } => 3,
            Effect::Destroy { .. } | Effect::Exile { .. } => 3,
            Effect::DamageTarget { .. }
            | Effect::DamagePlayers { .. }
            | Effect::LoseLife { .. } => 2,
            Effect::AddCounters { .. } | Effect::Pump { .. } | Effect::PumpBy { .. } => 2,
            Effect::Search { .. } | Effect::ReturnFromGraveyard { .. } => 3,
            Effect::GainLife { .. } | Effect::Scry { .. } | Effect::Surveil { .. } => 1,
            Effect::Discard {
                who: PlayerRef::You,
                ..
            }
            | Effect::Sacrifice {
                who: PlayerRef::You,
                ..
            } => -2,
            Effect::May { effects } | Effect::If { effects, .. } => mode_value(effects),
            _ => 1,
        };
    }
    v
}

pub const PILOT_VERSION: &str = "heuristic-3+tagbrain-3+phase-1";

#[derive(Clone)]
pub struct HeuristicPilot {
    pub plan: PlanProfile,
    activations: BTreeMap<(u32, u32, u8), u32>,
    mull_count: u32,
    kb: std::sync::Arc<crate::tagbrain::KnowledgeBase>,
    tag_cache: std::cell::RefCell<BTreeMap<u32, std::collections::BTreeSet<String>>>,
    /// Decisions led by the tag brain (low understanding) vs. assisted.
    pub brain_led: u32,
    pub brain_assisted: u32,
    /// Scores of the candidate plays of the last spell/ability decision: (action index, score).
    pub last_scores: Vec<(usize, f64)>,
    /// Learned ranker that decides when to deviate from the heuristic's top play.
    ranker: Option<std::sync::Arc<crate::ranker::Ranker>>,
    /// Decisions where the ranker overrode the heuristic.
    pub ranker_overrides: u32,
}

static PW: std::sync::OnceLock<std::sync::Arc<crate::phase::PhaseWeights>> =
    std::sync::OnceLock::new();

static PW_BASE: std::sync::OnceLock<std::sync::Arc<crate::phase::PhaseWeights>> =
    std::sync::OnceLock::new();
static KB_BASE: std::sync::OnceLock<std::sync::Arc<crate::tagbrain::KnowledgeBase>> =
    std::sync::OnceLock::new();

fn phase_weights() -> std::sync::Arc<crate::phase::PhaseWeights> {
    PW.get_or_init(|| std::sync::Arc::new(crate::phase::PhaseWeights::load_default()))
        .clone()
}

fn phase_weights_for(learned: bool) -> std::sync::Arc<crate::phase::PhaseWeights> {
    if learned {
        phase_weights()
    } else {
        PW_BASE
            .get_or_init(|| std::sync::Arc::new(crate::phase::PhaseWeights::load_base()))
            .clone()
    }
}

static KB: std::sync::OnceLock<std::sync::Arc<crate::tagbrain::KnowledgeBase>> =
    std::sync::OnceLock::new();

/// Pilot version including a fingerprint of the knowledge base (rules + learned weights) in use,
/// so manifests identify exactly which play knowledge produced a result.
pub fn pilot_version() -> String {
    let kb = KB.get_or_init(|| std::sync::Arc::new(crate::tagbrain::KnowledgeBase::load_default()));
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(serde_json::to_vec(&kb.rules).unwrap_or_default());
    let learned = kb.rules.iter().filter(|r| r.source == "learned").count();
    format!(
        "{PILOT_VERSION}+kb:{}({} rules, {} learned)+pw:{}+rk:{}",
        mtg_cards::scryfall::hex16(&h.finalize()),
        kb.rules.len(),
        learned,
        phase_weights().fingerprint(),
        crate::ranker::Ranker::load_default()
            .map(|r| r.fingerprint())
            .unwrap_or("none".into())
    )
}

impl HeuristicPilot {
    pub fn new(plan: PlanProfile) -> Self {
        let ranker = match (&plan.ranker, plan.use_ranker) {
            (_, false) => None,
            (Some(r), true) => Some(std::sync::Arc::new(r.clone())),
            (None, true) => crate::ranker::Ranker::load_default(),
        };
        let kb = if plan.use_learned {
            KB.get_or_init(|| std::sync::Arc::new(crate::tagbrain::KnowledgeBase::load_default()))
                .clone()
        } else {
            KB_BASE
                .get_or_init(|| {
                    let mut k = crate::tagbrain::KnowledgeBase::load_default();
                    k.rules.retain(|r| r.source != "learned");
                    std::sync::Arc::new(k)
                })
                .clone()
        };
        HeuristicPilot {
            plan,
            activations: BTreeMap::new(),
            mull_count: 0,
            kb,
            tag_cache: Default::default(),
            brain_led: 0,
            brain_assisted: 0,
            last_scores: vec![],
            ranker,
            ranker_overrides: 0,
        }
    }

    fn tags(&self, defs: &[CardDef], idx: u32) -> std::collections::BTreeSet<String> {
        self.tag_cache
            .borrow_mut()
            .entry(idx)
            .or_insert_with(|| crate::tagbrain::play_tags(&defs[idx as usize]))
            .clone()
    }

    /// How well the primary pilot understands a play (0-1): exact scripts with effects are well
    /// understood; stubs and approximations rely more on the tag brain.
    fn understanding(d: &CardDef) -> f64 {
        match d.tier {
            mtg_engine::Tier::A => 0.9,
            mtg_engine::Tier::B => 0.65,
            _ => 0.25,
        }
    }

    /// Blend the primary score with the tag-brain score. Returns (final, explanation).
    #[allow(clippy::too_many_arguments)]
    fn blend(
        &mut self,
        view: &InfoSetView,
        defs: &[CardDef],
        def_idx: u32,
        kind: &str,
        primary: f64,
        extra: BTreeMap<String, f64>,
        extra_tags: &[&str],
    ) -> (f64, String) {
        if !self.plan.tag_brain {
            return (primary, String::new());
        }
        let d = &defs[def_idx as usize];
        let mut tags = self.tags(defs, def_idx);
        for t in extra_tags {
            tags.insert(t.to_string());
        }
        // Conditional tags: does the card's function matter right now?
        let now = crate::tagspec::situational_tags(view, defs, def_idx, &tags);
        tags.extend(now);
        let tagf = |i: u32| self.tags(defs, i);
        let (feats, board) = crate::tagbrain::features(view, defs, &tagf);
        let b = crate::tagbrain::score(&self.kb, kind, &tags, &feats, &board, &extra);
        let u = Self::understanding(d);
        // The brain's scores are on a smaller scale than the pilot's; K converts them.
        const K: f64 = 2.0;
        let a = self.plan.tag_brain_assist;
        // Low understanding: the tag brain leads; high understanding: it nudges (assist weight).
        // Primary scores of understood cards are not rescaled: rescaling by tier would reorder
        // two equally understood options even when the brain has nothing to say.
        let primary_w = if u < 0.5 { 0.5 + 0.5 * u } else { 1.0 };
        let final_score = primary * primary_w + K * b.score * ((1.0 - u) + a * u);
        if u < 0.5 {
            self.brain_led += 1;
        } else if !b.fired.is_empty() {
            self.brain_assisted += 1;
        }
        let mode = if u < 0.5 { "lead" } else { "assist" };
        let expl = if b.fired.is_empty() {
            String::new()
        } else {
            format!("; tag brain ({mode}): {}", b.explain(3))
        };
        (final_score, expl)
    }
}

fn is_land_def(d: &CardDef) -> bool {
    d.front().type_line.has(CardType::Land)
}
fn has_land_face(d: &CardDef) -> bool {
    d.faces.iter().any(|f| f.type_line.has(CardType::Land))
        && matches!(d.layout, mtg_cards::Layout::ModalDfc)
        || is_land_def(d)
}
fn tag(d: &CardDef, t: &str) -> bool {
    d.tags.iter().any(|x| x == t)
}

/// Does effect list treat target index `i` as something to harm (true) or help (false)?
fn target_harmful(effects: &[Effect], i: u8) -> Option<bool> {
    for e in effects {
        let r = match e {
            Effect::Destroy {
                what: ObjRef::Target(t),
            }
            | Effect::Exile {
                what: ObjRef::Target(t),
            }
            | Effect::Bounce {
                what: ObjRef::Target(t),
            }
            | Effect::Tap {
                what: ObjRef::Target(t),
            } if *t == i => Some(true),
            Effect::DamageTarget { target, .. } | Effect::CounterSpell { target, .. }
                if *target == i =>
            {
                Some(true)
            }
            Effect::DamageDivided { first, count, .. } if i >= *first && i < first + count => {
                Some(true)
            }
            Effect::DiscardSelected {
                who: PlayerRef::Target(t),
                ..
            } if *t == i => Some(true),
            Effect::Discard {
                who: PlayerRef::Target(t),
                ..
            }
            | Effect::LoseLife {
                who: PlayerRef::Target(t),
                ..
            }
            | Effect::Sacrifice {
                who: PlayerRef::Target(t),
                ..
            }
            | Effect::Mill {
                who: PlayerRef::Target(t),
                ..
            } if *t == i => Some(true),
            Effect::AddCounters {
                what: ObjRef::Target(t),
                kind: mtg_engine::state::CounterKind::MinusOne,
                ..
            } if *t == i => Some(true),
            Effect::AddCounters {
                what: ObjRef::Target(t),
                ..
            }
            | Effect::Pump {
                what: ObjRef::Target(t),
                ..
            }
            | Effect::Untap {
                what: ObjRef::Target(t),
            }
            | Effect::CopySpell {
                what: ObjRef::Target(t),
                ..
            } if *t == i => Some(false),
            Effect::Draw {
                who: PlayerRef::Target(t),
                ..
            }
            | Effect::GainLife {
                who: PlayerRef::Target(t),
                ..
            } if *t == i => Some(false),
            Effect::ReturnFromGraveyard { target, .. } if *target == i => Some(false),
            Effect::May { effects } => target_harmful(effects, i),
            _ => None,
        };
        if r.is_some() {
            return r;
        }
    }
    None
}

/// Would these effects hurt my own board ("destroy all creatures")?
fn self_harm(effects: &[Effect], view: &InfoSetView, defs: &[CardDef]) -> bool {
    for e in effects {
        match e {
            Effect::Destroy {
                what: ObjRef::Each(sel),
            }
            | Effect::Exile {
                what: ObjRef::Each(sel),
            }
            | Effect::Bounce {
                what: ObjRef::Each(sel),
            }
            | Effect::DamageEach { filter: sel, .. } => {
                if sel.controller != Some(Who::Opponents) {
                    let mine = view
                        .battlefield
                        .iter()
                        .filter(|o| o.controller == view.me)
                        .filter(|o| {
                            let tl = &defs[o.def as usize].front().type_line;
                            sel.any_type.is_empty() || sel.any_type.iter().any(|t| tl.has(*t))
                        });
                    if mine.count() > 0 {
                        return true;
                    }
                }
            }
            Effect::Sacrifice {
                who: PlayerRef::EachPlayer,
                ..
            }
            | Effect::Discard {
                who: PlayerRef::EachPlayer,
                ..
            } => return true,
            Effect::DamagePlayers {
                who: PlayerRef::EachPlayer,
                n,
            }
            | Effect::LoseLife {
                who: PlayerRef::EachPlayer,
                n,
            } => {
                if let mtg_engine::script::Amount::N(x) = n {
                    if view.players[view.me as usize].life <= *x * 2 {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

impl HeuristicPilot {
    fn obj<'a>(&self, view: &'a InfoSetView, id: mtg_engine::ObjectId) -> Option<&'a ObjectView> {
        view.my_hand
            .iter()
            .chain(view.battlefield.iter())
            .chain(view.command.iter())
            .chain(view.stack.iter())
            .chain(view.choice_objects.iter())
            .chain(view.graveyards.iter().flatten())
            .find(|o| o.id == id)
    }

    fn controller_of_target(&self, view: &InfoSetView, t: &Target) -> Option<PlayerId> {
        match t {
            Target::Player(p) => Some(*p),
            Target::Object(o) => self.obj(view, *o).map(|x| x.controller),
            Target::None => None,
        }
    }

    /// Targets acceptable for effects? Harmful effects must hit opponents, helpful ones me.
    fn targets_ok(&self, view: &InfoSetView, effects: &[Effect], targets: &[Target]) -> bool {
        for (i, t) in targets.iter().enumerate() {
            let Some(c) = self.controller_of_target(view, t) else {
                continue;
            };
            match target_harmful(effects, i as u8) {
                Some(true) if c == view.me => return false,
                Some(false) if c != view.me => return false,
                _ => {}
            }
        }
        true
    }

    fn target_value(&self, view: &InfoSetView, defs: &[CardDef], targets: &[Target]) -> i32 {
        // Prefer hitting the opponent with the lowest life; prefer bigger creatures as targets.
        let mut v = 0;
        for t in targets {
            match t {
                Target::Player(p) if *p != view.me => {
                    v += 50 - view.players[*p as usize].life.min(50)
                }
                Target::Object(o) => {
                    if let Some(x) = self.obj(view, *o) {
                        v += x.power + defs[x.def as usize].front().mana_cost.mana_value() as i32;
                    }
                }
                _ => {}
            }
        }
        v
    }

    fn my_lands(&self, view: &InfoSetView, defs: &[CardDef]) -> usize {
        view.battlefield
            .iter()
            .filter(|o| o.controller == view.me && is_land_def(&defs[o.def as usize]))
            .count()
    }

    fn produced_colors(&self, view: &InfoSetView, defs: &[CardDef]) -> mtg_cards::Colors {
        let mut c = mtg_cards::Colors::NONE;
        for o in view.battlefield.iter().filter(|o| o.controller == view.me) {
            c = c.union(def_colors(&defs[o.def as usize]));
        }
        c
    }

    fn mulligan(&self, view: &InfoSetView, defs: &[CardDef]) -> (bool, String) {
        let lands = view
            .my_hand
            .iter()
            .filter(|o| has_land_face(&defs[o.def as usize]))
            .count() as u32;
        let plays = view.my_hand.iter().filter(|o| {
            let d = &defs[o.def as usize];
            !is_land_def(d)
                && (d.front().mana_cost.mana_value() <= self.plan.mulligan.need_play_by_mv
                    || tag(d, "ramp"))
        });
        let plays = plays.count();
        let m = &self.plan.mulligan;
        let keep = (lands >= m.min_lands && lands <= m.max_lands && plays >= 1)
            || (lands >= 1 && self.mulligans_taken(view) >= m.keep_any_after)
            || self.mulligans_taken(view) >= 4;
        (
            keep,
            format!(
                "{lands} lands, {plays} early plays; keep range {}-{} lands",
                m.min_lands, m.max_lands
            ),
        )
    }

    fn mulligans_taken(&self, _view: &InfoSetView) -> u32 {
        self.mull_count
    }

    /// Value of keeping a card (higher = keep): used for bottom/discard/put-back choices.
    fn keep_value(
        &self,
        view: &InfoSetView,
        defs: &[CardDef],
        o: &ObjectView,
        lands_total: usize,
    ) -> i32 {
        let d = &defs[o.def as usize];
        if is_land_def(d) {
            return if lands_total <= 4 {
                20
            } else if lands_total <= 6 {
                8
            } else {
                1
            };
        }
        let mv = d.front().mana_cost.mana_value() as i32;
        let pri = *self.plan.card_priorities.get(&d.name).unwrap_or(&0);
        let avail = self.my_lands(view, defs) as i32 + 1;
        10 + pri * 2 - (mv - avail).max(0) * 2
    }

    fn choose_impl(&mut self, ctx: &PilotContext) -> Choice {
        self.last_scores.clear();
        let view = ctx.view;
        let defs = ctx.defs;
        let acts = ctx.actions;
        let find = |pred: &dyn Fn(&Action) -> bool| acts.iter().position(|a| pred(a));
        match &view.pending {
            Pending::Mulligan { .. } => {
                let (keep, why) = self.mulligan(view, defs);
                let want = if keep { Action::Keep } else { Action::Mulligan };
                let i = find(&|a| *a == want).unwrap_or(0);
                if !keep {
                    self.mull_count += 1;
                }
                return Choice {
                    index: i,
                    reason: Some(format!("{}: {why}", if keep { "keep" } else { "mulligan" })),
                };
            }
            Pending::Bottom { .. } | Pending::Discard { .. } => {
                let lands_total = view
                    .my_hand
                    .iter()
                    .filter(|o| is_land_def(&defs[o.def as usize]))
                    .count()
                    + self.my_lands(view, defs);
                let mut best = (i32::MAX, 0usize, String::new());
                for (i, a) in acts.iter().enumerate() {
                    if let Action::Bottom(c) | Action::Discard(c) = a {
                        if let Some(o) = self.obj(view, *c) {
                            let v = self.keep_value(view, defs, o, lands_total);
                            if v < best.0 {
                                best = (v, i, o.name.clone());
                            }
                        }
                    }
                }
                return Choice {
                    index: best.1,
                    reason: Some(format!("lowest keep value: {}", best.2)),
                };
            }
            Pending::DeclareAttackers { player } => return self.attack(view, defs, acts, *player),
            Pending::DeclareBlockers { .. } => return self.block(view, acts),
            Pending::YesNo { prompt, .. } if prompt.starts_with("pay ") => {
                // "Unless you pay": pay when affordable, keeping mana for our own turn.
                let cost = prompt[4..]
                    .split(' ')
                    .next()
                    .and_then(|c| mtg_cards::ManaCost::parse(c).ok())
                    .map(|c| c.mana_value())
                    .unwrap_or(99);
                let my_turn = view.active == view.me;
                // Paying to keep our own permanent (echo, upkeep costs) is always worth it.
                let keeps_ours = prompt.contains("to prevent: sacrifice This");
                let pay = view.mana_available >= cost
                    && (!my_turn || keeps_ours || view.mana_available >= cost + 2);
                let want = Action::ChooseOption(if pay { 1 } else { 0 });
                return Choice {
                    index: find(&|a| *a == want).unwrap_or(0),
                    reason: Some(format!(
                        "{} {cost} (mana available {})",
                        if pay { "pay" } else { "decline to pay" },
                        view.mana_available
                    )),
                };
            }
            Pending::CommanderToCommandZone { .. } | Pending::YesNo { .. } => {
                return Choice {
                    index: find(&|a| *a == Action::ChooseOption(1)).unwrap_or(0),
                    reason: Some("yes".into()),
                };
            }
            Pending::AssignDamage { .. } | Pending::LegendRule { .. } => {
                return Choice {
                    index: 0,
                    reason: None,
                }
            }
            Pending::ChooseTargets {
                trigger,
                options,
                modes,
                ..
            } => {
                let tr_owned = match &trigger.granted {
                    Some(t) => (**t).clone(),
                    None => defs[trigger.def as usize].faces[trigger.face as usize].triggers
                        [trigger.index as usize]
                        .clone(),
                };
                let tr = &tr_owned;
                let mut best = (i32::MIN, 0);
                for (i, t) in options.iter().enumerate() {
                    // Modal triggers: judge each option by its mode's effects.
                    let (effects, mode_bonus) =
                        match modes.get(i).and_then(|m| tr.modes.get(*m as usize)) {
                            Some((_, e)) => (e.clone(), mode_value(e)),
                            None => (tr.effects.clone(), 0),
                        };
                    let ok = self.targets_ok(view, &effects, t);
                    let v = mode_bonus * 10
                        + if ok {
                            1000 + self.target_value(view, defs, t)
                        } else {
                            self.target_value(view, defs, t) - 1000
                        };
                    if v > best.0 {
                        best = (v, i);
                    }
                }
                return Choice {
                    index: best.1,
                    reason: Some("trigger target".into()),
                };
            }
            Pending::CastFree { options, .. } => {
                // Cast a spell from an effect: the option whose targets suit its effects.
                let mut best = (i32::MIN, 0usize);
                for (i, o) in options.iter().enumerate() {
                    let effects = self
                        .obj(view, o.card)
                        .map(|ov| {
                            let f = &defs[ov.def as usize].faces[o.face as usize];
                            match f.spell.as_ref() {
                                Some(sp) if sp.modes.is_empty() => sp.effects.clone(),
                                Some(sp) => sp
                                    .modes
                                    .get(o.mode as usize)
                                    .map(|m| m.1.clone())
                                    .unwrap_or_default(),
                                None => vec![],
                            }
                        })
                        .unwrap_or_default();
                    let ok = self.targets_ok(view, &effects, &o.targets);
                    let v =
                        if ok { 1000 } else { -1000 } + self.target_value(view, defs, &o.targets);
                    if v > best.0 {
                        best = (v, i);
                    }
                }
                return Choice {
                    index: acts
                        .iter()
                        .position(|a| *a == Action::ChooseOption(best.1 as u32))
                        .unwrap_or(0),
                    reason: Some("cast from an effect".into()),
                };
            }
            Pending::Choose {
                purpose,
                picked,
                min,
                max,
                ..
            } => return self.pick(view, defs, acts, purpose, picked.len() as u32, *min, *max),
            Pending::Priority { .. } => {}
            _ => {
                return Choice {
                    index: 0,
                    reason: None,
                }
            }
        }
        // ---- priority ----
        let pass = find(&|a| *a == Action::PassPriority).unwrap_or(0);
        let my_turn = view.active == view.me;
        if !view.stack.is_empty() {
            return self.respond(view, defs, acts).unwrap_or(Choice {
                index: pass,
                reason: None,
            });
        }
        if !my_turn {
            // Instant-speed plays at the end of the turn before ours... approximated as any
            // opponent's end step: removal on the biggest threat, draw spells, flash creatures.
            if view.step == Step::End {
                if let Some(c) = self.end_step_play(view, defs, acts) {
                    return c;
                }
            }
            return Choice {
                index: pass,
                reason: None,
            };
        }
        if !view.step.is_main() {
            return Choice {
                index: pass,
                reason: None,
            };
        }
        // 1. Land drop.
        let land_actions: Vec<usize> = acts
            .iter()
            .enumerate()
            .filter(|(_, a)| matches!(a, Action::PlayLand { .. }))
            .map(|(i, _)| i)
            .collect();
        if !land_actions.is_empty() {
            let have = self.produced_colors(view, defs);
            let need = self.hand_color_needs(view, defs);
            let lands_now = self.my_lands(view, defs) as u32;
            let want_untapped = view.my_hand.iter().any(|o| {
                let d = &defs[o.def as usize];
                !is_land_def(d) && d.front().mana_cost.mana_value() == lands_now + 1
            });
            let mut best = (i32::MIN, land_actions[0], String::new());
            for &i in &land_actions {
                if let Action::PlayLand { card, face } = &acts[i] {
                    let Some(o) = self.obj(view, *card) else {
                        continue;
                    };
                    let d = &defs[o.def as usize];
                    let f = &d.faces[*face as usize];
                    let cols = def_colors(d);
                    let mut v = 0;
                    // Plays this land enables this turn: color sources per color after playing it.
                    if !f.enters_tapped {
                        let mut sources = [0u32; 5];
                        for b in view.battlefield.iter().filter(|b| {
                            b.controller == view.me && is_land_def(&defs[b.def as usize])
                        }) {
                            for c in def_colors(&defs[b.def as usize]).iter() {
                                sources[c as usize] += 1;
                            }
                        }
                        for c in cols.iter() {
                            sources[c as usize] += 1;
                        }
                        let total = lands_now + 1;
                        let enabled = view.my_hand.iter().filter(|h| h.id != *card).any(|h| {
                            let hd = &defs[h.def as usize];
                            let mc = &hd.front().mana_cost;
                            !is_land_def(hd)
                                && mc.exists
                                && mc.mana_value() <= total
                                && mtg_cards::Color::ALL
                                    .iter()
                                    .all(|c| mc.pips(*c) <= sources[*c as usize])
                        });
                        if enabled {
                            v += 6;
                        }
                    }
                    v += 3 * cols
                        .intersect(need)
                        .iter()
                        .filter(|c| !have.contains(*c))
                        .count() as i32;
                    v += cols.intersect(need).count() as i32;
                    if f.enters_tapped {
                        v += if want_untapped { -4 } else { 1 };
                    }
                    if self.plan.tag_brain {
                        let mut extra = BTreeMap::new();
                        extra.insert("castable_now".to_string(), want_untapped as u8 as f64);
                        let tags = self.tags(defs, o.def);
                        let tagf = |i: u32| self.tags(defs, i);
                        let (feats, board) = crate::tagbrain::features(view, defs, &tagf);
                        v += (crate::tagbrain::score(
                            &self.kb, "land", &tags, &feats, &board, &extra,
                        )
                        .score
                            * 0.5)
                            .round() as i32;
                    }
                    if *face > 0 {
                        v -= 3; // prefer keeping the spell side of modal double-faced cards
                    }
                    if v > best.0 {
                        best = (v, i, o.name.clone());
                    }
                }
            }
            return Choice {
                index: best.1,
                reason: Some(format!(
                    "land drop: {} (color/tempo score {})",
                    best.2, best.0
                )),
            };
        }
        // 2. Spells.
        let turn = view.players[view.me as usize].turns_taken;
        let phase = crate::phase::assess(view, defs);
        let pw = phase_weights_for(self.plan.use_learned);
        // Keep mana open for the cheapest counterspell in hand (from turn 3, if opponents can act).
        let opponents_act = view
            .players
            .iter()
            .any(|p| p.id != view.me && !p.lost && p.kind == mtg_engine::PlayerKind::Active);
        let reserve: u32 = if turn >= 3 && opponents_act {
            view.my_hand
                .iter()
                .filter(|o| tag(&defs[o.def as usize], "counterspell"))
                .map(|o| defs[o.def as usize].front().mana_cost.mana_value())
                .min()
                .unwrap_or(0)
        } else {
            0
        };
        let mut best: Option<(i32, usize, String)> = None;
        for (i, a) in acts.iter().enumerate() {
            let (score, why) = match a {
                Action::Cast {
                    card,
                    face,
                    x,
                    targets,
                    mode,
                    ..
                } => {
                    let Some(o) = self.obj(view, *card) else {
                        continue;
                    };
                    let d = &defs[o.def as usize];
                    if self.plan.hold_up.contains(&d.name) && !opponents_act {
                        continue;
                    }
                    if tag(d, "counterspell") {
                        continue; // counterspells are cast only in response
                    }
                    let f = &d.faces[*face as usize];
                    let cost_mv = f.mana_cost.mana_value() + *x;
                    if reserve > 0
                        && view.mana_available < cost_mv + reserve
                        && o.zone != Zone::Command
                        && !(tag(d, "ramp") && phase.phase == crate::phase::GamePhase::Early)
                    {
                        continue;
                    }
                    let effects: Vec<Effect> = match &f.spell {
                        Some(sp) if !sp.modes.is_empty() => {
                            sp.modes[(*mode as usize).min(sp.modes.len() - 1)].1.clone()
                        }
                        Some(sp) => sp.effects.clone(),
                        None => vec![],
                    };
                    if !self.targets_ok(view, &effects, targets) || self_harm(&effects, view, defs)
                    {
                        continue;
                    }
                    // Spells whose only effects need targets we must not hit are skipped above;
                    // stubbed spells (no script) are still cast to use mana.
                    let mut mv = f.mana_cost.mana_value() as i32 + *x as i32;
                    // Kicked or other alternative casts: value by the total mana spent.
                    if let Action::Cast { alt, .. } = a {
                        if *alt > 0 {
                            if let Some(ac) = f.alt_costs.get((*alt - 1) as usize) {
                                if ac.label == "kicker" {
                                    mv = ac.cost.mana_value() as i32 + *x as i32;
                                }
                                // Card and life costs: prefer the normal cost when both work.
                                mv -= ac.life as i32 / 2
                                    + 3 * ac.exile_from_hand.is_some() as i32
                                    + 3 * ac.sacrifice.is_some() as i32;
                            }
                        }
                    }
                    let mut s =
                        10 + mv * 2 + *self.plan.card_priorities.get(&d.name).unwrap_or(&0) * 2;
                    let mut why = vec![format!("mv {mv}")];
                    // Game phase: what this kind of card is worth now (ramp early, finishers late).
                    if self.plan.phase_weight > 0.0 {
                        let ptags = self.tags(defs, o.def);
                        let (pv, parts) = pw.value(&ptags, &phase);
                        let adj = (pv * 1.5 * self.plan.phase_weight).round() as i32;
                        if adj != 0 {
                            s += adj;
                            let top: Vec<String> = parts
                                .iter()
                                .take(2)
                                .map(|(t, v)| format!("{t} {v:+.1}"))
                                .collect();
                            why.push(format!(
                                "{}: {adj:+} ({})",
                                phase.describe(),
                                top.join(", ")
                            ));
                        }
                    }
                    if o.zone == Zone::Command {
                        s += 4;
                        why.push("commander".into());
                    }
                    if f.type_line.has(CardType::Creature) {
                        s += 1;
                    }
                    s += self.target_value(view, defs, targets);
                    // Tag brain.
                    let mut extra = BTreeMap::new();
                    extra.insert(
                        "mana_left_after".to_string(),
                        view.mana_available as f64 - mv as f64,
                    );
                    extra.insert("x".to_string(), *x as f64);
                    let tax = view.players[view.me as usize]
                        .commander_tax
                        .first()
                        .copied()
                        .unwrap_or(0) as f64;
                    extra.insert("commander_tax".to_string(), tax);
                    let dup = f.type_line.has_super(mtg_cards::Supertype::Legendary)
                        && view
                            .battlefield
                            .iter()
                            .any(|b| b.controller == view.me && b.name == f.name);
                    extra.insert("dup_legend".to_string(), dup as u8 as f64);
                    let me_p = &view.players[view.me as usize];
                    extra.insert(
                        "land_drop_left".to_string(),
                        (me_p.lands_played < me_p.land_plays_allowed
                            && view
                                .my_hand
                                .iter()
                                .any(|h| is_land_def(&defs[h.def as usize])))
                            as u8 as f64,
                    );
                    let is_cmd = o.zone == Zone::Command;
                    let extra_tags: Vec<&str> = if is_cmd {
                        vec!["commander_cast"]
                    } else {
                        vec![]
                    };
                    let d_idx = o.def;
                    let (fs, expl) =
                        self.blend(view, defs, d_idx, "cast", s as f64, extra, &extra_tags);
                    if Self::understanding(&defs[d_idx as usize]) < 0.5 && fs < -5.0 {
                        continue; // the tag brain judges this play not worth making now
                    }
                    (fs.round() as i32, format!("{}{}", why.join(", "), expl))
                }
                Action::Activate {
                    source,
                    ability,
                    targets,
                } => {
                    let Some(o) = self.obj(view, *source) else {
                        continue;
                    };
                    let d = &defs[o.def as usize];
                    let key = (view.turn, source.0, *ability);
                    if *self.activations.get(&key).unwrap_or(&0) >= 2 {
                        continue;
                    }
                    let own = d.faces[0].activated.len();
                    let ability_def = if (*ability as usize) < own {
                        d.faces[0].activated.get(*ability as usize)
                    } else {
                        o.granted_abilities.get(*ability as usize - own)
                    };
                    match ability_def {
                        Some(ActivatedDef::Equip { .. }) => {
                            let Some(Target::Object(t)) = targets.first() else {
                                continue;
                            };
                            let Some(to) = self.obj(view, *t) else {
                                continue;
                            };
                            if view.step != Step::Main1 || to.summoning_sick {
                                continue;
                            }
                            (5 + to.power, format!("equip onto {}", to.name))
                        }
                        Some(ActivatedDef::Ability(ab)) => {
                            if !self.targets_ok(view, &ab.effects, targets)
                                || self_harm(&ab.effects, view, defs)
                            {
                                continue;
                            }
                            let mut s = 0;
                            for e in &ab.effects {
                                s += match e {
                                    Effect::Draw {
                                        who: PlayerRef::You,
                                        ..
                                    } => 4,
                                    Effect::CreateToken { .. } => 3,
                                    Effect::AddCounters { .. } => 2,
                                    Effect::Search { .. } => 4,
                                    Effect::DamageTarget { .. }
                                    | Effect::DamagePlayers { .. }
                                    | Effect::LoseLife {
                                        who: PlayerRef::EachOpponent,
                                        ..
                                    } => 2,
                                    _ => 0,
                                };
                            }
                            if ab.cost.discard_self {
                                // Cycling: only when the card is far from castable.
                                let mv = d.front().mana_cost.mana_value() as i32;
                                if mv <= self.my_lands(view, defs) as i32 + 2 {
                                    continue;
                                }
                            }
                            // Don't sacrifice a mana source for value while still developing mana.
                            let is_mana_source = !d.front().mana_abilities.is_empty();
                            if ab.cost.sacrifice_self
                                && is_mana_source
                                && (self.my_lands(view, defs) < 7 || view.mana_available < 8)
                            {
                                continue;
                            }
                            if s <= 0 {
                                continue;
                            }
                            let mut extra = BTreeMap::new();
                            let cost = ab.cost.mana.as_ref().map(|m| m.mana_value()).unwrap_or(0);
                            extra.insert(
                                "mana_left_after".to_string(),
                                view.mana_available as f64 - cost as f64,
                            );
                            let mut et: Vec<&str> = vec![];
                            if ab.cost.sacrifice_self {
                                et.push("self_sacrifice");
                            }
                            let d_idx = o.def;
                            let (fs, expl) =
                                self.blend(view, defs, d_idx, "activate", s as f64, extra, &et);
                            (fs.round() as i32, format!("{}{}", ab.text, expl))
                        }
                        None => continue,
                    }
                }
                _ => continue,
            };
            self.last_scores.push((i, score as f64));
            if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                best = Some((score, i, why));
            }
        }
        // Learned ranker: deviate from the heuristic's top play when the model predicts a gain.
        if let (Some(rk), Some((_, h, _))) = (self.ranker.clone(), best.as_ref()) {
            let h = *h;
            let pass = acts.iter().position(|a| *a == Action::PassPriority);
            let mut cands: Vec<usize> = self.last_scores.iter().map(|x| x.0).collect();
            if let Some(p) = pass {
                cands.push(p);
            }
            let tagf = |i: u32| self.tags(defs, i);
            let fh = crate::ranker::features(view, defs, &acts[h], &tagf);
            let mut top = (rk.margin, h);
            for &c in &cands {
                if c == h {
                    continue;
                }
                let fc = crate::ranker::features(view, defs, &acts[c], &tagf);
                let gain = rk.predict_gain(&fc, &fh);
                if gain > top.0 {
                    top = (gain, c);
                }
            }
            if top.1 != h {
                self.ranker_overrides += 1;
                let gain = top.0;
                let i = top.1;
                if acts[i] == Action::PassPriority {
                    return Choice {
                        index: i,
                        reason: Some(format!(
                            "pass (ranker: predicted {gain:+.2} turns over the heuristic's play)"
                        )),
                    };
                }
                best = Some((
                    best.as_ref().unwrap().0,
                    i,
                    format!("ranker: predicted {gain:+.2} turns over the heuristic's play"),
                ));
            }
        }
        if let Some((s, i, why)) = best {
            if let Action::Activate {
                source, ability, ..
            } = &acts[i]
            {
                *self
                    .activations
                    .entry((view.turn, source.0, *ability))
                    .or_default() += 1;
            }
            let name = match &acts[i] {
                Action::Cast { card, .. } => self
                    .obj(view, *card)
                    .map(|o| o.name.clone())
                    .unwrap_or_default(),
                Action::Activate { source, .. } => self
                    .obj(view, *source)
                    .map(|o| o.name.clone())
                    .unwrap_or_default(),
                _ => String::new(),
            };
            return Choice {
                index: i,
                reason: Some(format!("{} (score {s}: {why})", name)),
            };
        }
        Choice {
            index: pass,
            reason: None,
        }
    }

    /// Effects of the cast spell (mode-aware).
    fn cast_effects(defs: &[CardDef], o: &ObjectView, face: u8, mode: u8) -> Vec<Effect> {
        let f = &defs[o.def as usize].faces[face as usize];
        match &f.spell {
            Some(sp) if !sp.modes.is_empty() => {
                sp.modes[(mode as usize).min(sp.modes.len() - 1)].1.clone()
            }
            Some(sp) => sp.effects.clone(),
            None => vec![],
        }
    }

    /// Respond to the top of the stack: counter an opponent's threatening spell.
    fn respond(&self, view: &InfoSetView, defs: &[CardDef], acts: &[Action]) -> Option<Choice> {
        let top = view.stack.last()?;
        if top.controller == view.me {
            return None;
        }
        let td = &defs[top.def as usize];
        let tf = td.front();
        // Threat: mana value, commanders, and spells that would hit our permanents or us.
        let mut threat = tf.mana_cost.mana_value() as i32;
        if top.is_commander {
            threat += 5;
        }
        if tag(td, "sweeper") || tag(td, "win_con_candidate") || tag(td, "extra_turn") {
            threat += 4;
        }
        if tag(td, "removal") {
            threat += 2;
        }
        if threat < 4 {
            return None;
        }
        let mut best: Option<(i32, usize, String)> = None;
        for (i, a) in acts.iter().enumerate() {
            if let Action::Cast {
                card,
                face,
                targets,
                mode,
                ..
            } = a
            {
                let Some(o) = self.obj(view, *card) else {
                    continue;
                };
                let effs = Self::cast_effects(defs, o, *face, *mode);
                let counters_top = effs.iter().enumerate().any(|(_, e)| matches!(e, Effect::CounterSpell { target, .. } if targets.get(*target as usize) == Some(&Target::Object(top.id))));
                if !counters_top {
                    continue;
                }
                let cost = defs[o.def as usize].faces[*face as usize]
                    .mana_cost
                    .mana_value() as i32;
                let score = threat * 2 - cost;
                if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                    best = Some((score, i, o.name.clone()));
                }
            }
        }
        best.map(|(_, i, name)| Choice {
            index: i,
            reason: Some(format!(
                "counter {} (threat {threat}) with {name}",
                top.name
            )),
        })
    }

    /// Instant-speed plays on an opponent's end step.
    fn end_step_play(
        &self,
        view: &InfoSetView,
        defs: &[CardDef],
        acts: &[Action],
    ) -> Option<Choice> {
        let mut best: Option<(i32, usize, String)> = None;
        for (i, a) in acts.iter().enumerate() {
            let Action::Cast {
                card,
                face,
                targets,
                mode,
                ..
            } = a
            else {
                continue;
            };
            let Some(o) = self.obj(view, *card) else {
                continue;
            };
            let d = &defs[o.def as usize];
            if tag(d, "counterspell") {
                continue;
            }
            let effs = Self::cast_effects(defs, o, *face, *mode);
            if !self.targets_ok(view, &effs, targets) || self_harm(&effs, view, defs) {
                continue;
            }
            let f = &d.faces[*face as usize];
            let mut score = 0;
            for e in &effs {
                score += match e {
                    Effect::Draw {
                        who: PlayerRef::You,
                        ..
                    } => 6,
                    Effect::Destroy { .. }
                    | Effect::Exile { .. }
                    | Effect::Bounce { .. }
                    | Effect::DamageTarget { .. } => 2 + self.target_value(view, defs, targets),
                    Effect::CreateToken { .. } => 3,
                    _ => 0,
                };
            }
            if f.spell.is_none() && f.type_line.has(CardType::Creature) {
                score += 4 + f.mana_cost.mana_value() as i32; // flash creature
            }
            if score <= 2 {
                continue;
            }
            if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                best = Some((score, i, o.name.clone()));
            }
        }
        best.map(|(s, i, n)| Choice {
            index: i,
            reason: Some(format!("end-step play {n} (score {s})")),
        })
    }

    fn hand_color_needs(&self, view: &InfoSetView, defs: &[CardDef]) -> mtg_cards::Colors {
        let mut c = mtg_cards::Colors::NONE;
        for o in view
            .my_hand
            .iter()
            .chain(view.command.iter().filter(|o| o.owner == view.me))
        {
            c = c.union(defs[o.def as usize].front().mana_cost.colors());
        }
        c
    }

    fn attack(
        &self,
        view: &InfoSetView,
        defs: &[CardDef],
        acts: &[Action],
        me: PlayerId,
    ) -> Choice {
        // Target choice (transparent politics v1): an opponent we can kill this turn, otherwise the
        // biggest threat (board power, commander out), ties to the lowest life.
        let my_power: i32 = view
            .battlefield
            .iter()
            .filter(|o| {
                o.controller == me
                    && !o.tapped
                    && !o.summoning_sick
                    && defs[o.def as usize]
                        .front()
                        .type_line
                        .has(CardType::Creature)
            })
            .map(|o| o.power.max(0))
            .sum();
        let threat = |pid: PlayerId| -> i32 {
            let board: i32 = view
                .battlefield
                .iter()
                .filter(|o| {
                    o.controller == pid
                        && defs[o.def as usize]
                            .front()
                            .type_line
                            .has(CardType::Creature)
                })
                .map(|o| o.power.max(0))
                .sum();
            let cmd = view
                .battlefield
                .iter()
                .any(|o| o.controller == pid && o.is_commander) as i32
                * 5;
            board + cmd
        };
        let alive: Vec<&mtg_engine::view::PlayerView> = view
            .players
            .iter()
            .filter(|p| p.id != me && !p.lost)
            .collect();
        let opp = alive
            .iter()
            .find(|p| p.life <= my_power)
            .or_else(|| {
                alive
                    .iter()
                    .max_by_key(|p| (threat(p.id), -p.life, std::cmp::Reverse(p.id)))
            })
            .map(|p| p.id);
        let blockers: Vec<&ObjectView> = view
            .battlefield
            .iter()
            .filter(|o| {
                Some(o.controller) == opp
                    && !o.tapped
                    && defs[o.def as usize]
                        .front()
                        .type_line
                        .has(CardType::Creature)
            })
            .collect();
        for (i, a) in acts.iter().enumerate() {
            if let Action::Attack {
                attacker,
                target: AttackTarget::Player(p),
            } = a
            {
                if Some(*p) != opp {
                    continue;
                }
                let Some(o) = self.obj(view, *attacker) else {
                    continue;
                };
                if o.power <= 0 {
                    continue;
                }
                let bad_block = blockers
                    .iter()
                    .any(|b| b.power >= o.toughness && b.toughness > o.power);
                if bad_block {
                    continue;
                }
                return Choice {
                    index: i,
                    reason: Some(format!("attack with {} ({} power)", o.name, o.power)),
                };
            }
        }
        // Forced attackers (must attack) or nothing left: finish if allowed, else first attack.
        match acts.iter().position(|a| *a == Action::FinishDeclaration) {
            Some(i) => Choice {
                index: i,
                reason: None,
            },
            None => Choice {
                index: 0,
                reason: Some("forced attack".into()),
            },
        }
    }

    fn block(&self, view: &InfoSetView, acts: &[Action]) -> Choice {
        let incoming: i32 = view
            .combat
            .as_ref()
            .map(|c| {
                c.attackers
                    .iter()
                    .filter(|a| !a.blocked)
                    .filter_map(|a| self.obj(view, a.id))
                    .map(|o| o.power.max(0))
                    .sum()
            })
            .unwrap_or(0);
        let life = view.players[view.me as usize].life;
        let mut best: Option<(i32, usize)> = None;
        for (i, a) in acts.iter().enumerate() {
            if let Action::Block { blocker, attacker } = a {
                let (Some(b), Some(at)) = (self.obj(view, *blocker), self.obj(view, *attacker))
                else {
                    continue;
                };
                let kills = b.power >= at.toughness;
                let survives = b.toughness > at.power;
                let v = if kills && survives {
                    100 + at.power
                } else if incoming >= life {
                    50 + at.power - b.power
                } else if kills && b.power <= at.power {
                    10
                } else {
                    continue;
                };
                if best.map(|x| v > x.0).unwrap_or(true) {
                    best = Some((v, i));
                }
            }
        }
        match best {
            Some((_, i)) => Choice {
                index: i,
                reason: Some("block".into()),
            },
            None => Choice {
                index: acts
                    .iter()
                    .position(|a| *a == Action::FinishDeclaration)
                    .unwrap_or(0),
                reason: None,
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn pick(
        &self,
        view: &InfoSetView,
        defs: &[CardDef],
        acts: &[Action],
        purpose: &str,
        picked: u32,
        min: u32,
        max: u32,
    ) -> Choice {
        let finish = acts.iter().position(|a| *a == Action::FinishDeclaration);
        let lands_total = self.my_lands(view, defs)
            + view
                .my_hand
                .iter()
                .filter(|o| is_land_def(&defs[o.def as usize]))
                .count();
        let options: Vec<(usize, &ObjectView)> = acts
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                if let Action::Pick(o) = a {
                    self.obj(view, *o).map(|x| (i, x))
                } else {
                    None
                }
            })
            .collect();
        if options.is_empty() {
            return Choice {
                index: finish.unwrap_or(0),
                reason: None,
            };
        }
        let score = |o: &ObjectView| -> i32 {
            let d = &defs[o.def as usize];
            match purpose {
                _ if purpose == "search" || purpose.starts_with("dig: pick cards to put") => {
                    if is_land_def(d) {
                        let need = self.hand_color_needs(view, defs);
                        let have = self.produced_colors(view, defs);
                        10 + 5 * def_colors(d)
                            .intersect(need)
                            .iter()
                            .filter(|c| !have.contains(*c))
                            .count() as i32
                            + def_colors(d).count() as i32
                    } else {
                        10 + *self.plan.card_priorities.get(&d.name).unwrap_or(&0) * 3
                            + d.front().mana_cost.mana_value().min(6) as i32
                    }
                }
                "sacrifice" => {
                    -(d.front().mana_cost.mana_value() as i32)
                        - if o.power > 0 { o.power } else { 0 }
                        + 0
                }
                "put a land onto the battlefield" => 10,
                // "Choose a card": what follows harms or helps the chosen cards.
                "choose (harmful)" | "choose (helpful)" => {
                    let value = d.front().mana_cost.mana_value() as i32 + o.power.max(0);
                    let mine = o.controller == view.me;
                    if mine == (purpose == "choose (helpful)") {
                        value
                    } else {
                        -value
                    }
                }
                _ if purpose.starts_with("scry") || purpose.starts_with("surveil") => {
                    // Pick = send away. Send lands when flooding, expensive spells when short on lands.
                    if is_land_def(d) {
                        if lands_total >= 6 {
                            10
                        } else {
                            -10
                        }
                    } else if d.front().mana_cost.mana_value() as usize > lands_total + 3 {
                        5
                    } else {
                        -5
                    }
                }
                // discard / put on top: pick the least useful card
                _ => -self.keep_value(view, defs, o, lands_total),
            }
        };
        let is_scry = purpose.starts_with("scry") || purpose.starts_with("surveil");
        let mut best = options[0];
        let mut best_s = score(best.1);
        for &(i, o) in &options[1..] {
            let s = score(o);
            if s > best_s {
                best = (i, o);
                best_s = s;
            }
        }
        if picked >= min && (is_scry && best_s <= 0) {
            return Choice {
                index: finish.unwrap_or(0),
                reason: Some("keep the rest".into()),
            };
        }
        let _ = max;
        Choice {
            index: best.0,
            reason: Some(format!("{purpose}: {}", best.1.name)),
        }
    }
}

fn def_colors(d: &CardDef) -> mtg_cards::Colors {
    let mut c = mtg_cards::Colors::NONE;
    for f in &d.faces {
        for m in &f.mana_abilities {
            match &m.prod {
                ManaProd::Fixed(v) => v.iter().filter_map(|t| t.color()).for_each(|x| c.insert(x)),
                ManaProd::OneOf(s) => s.iter().filter_map(|t| t.color()).for_each(|x| c.insert(x)),
                _ => c = mtg_cards::Colors::ALL,
            }
        }
    }
    c
}

impl Pilot for HeuristicPilot {
    fn name(&self) -> &'static str {
        "heuristic"
    }
    fn version(&self) -> &'static str {
        PILOT_VERSION
    }
    fn choose(&mut self, ctx: &PilotContext) -> Choice {
        let c = self.choose_impl(ctx);
        debug_assert!(c.index < ctx.actions.len());
        Choice {
            index: c.index.min(ctx.actions.len() - 1),
            reason: c.reason,
        }
    }
}
