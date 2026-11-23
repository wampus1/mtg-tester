//! Actions, legal-action enumeration and application.
use crate::behavior::{ActivatedDef, Keyword, ManaProd, StaticDef};
use crate::events::EventKind;
use crate::mana::{self, ManaSource, ManaType, ManaTypeSet, OutputSlot, SourceOption};
use crate::state::*;
use mtg_cards::{CardType, ManaCost, Supertype};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Action {
    Keep,
    Mulligan,
    Bottom(ObjectId),
    PassPriority,
    PlayLand {
        card: ObjectId,
        face: u8,
    },
    Cast {
        card: ObjectId,
        face: u8,
        x: u32,
        targets: Vec<Target>,
        mode: u8,
        /** 0 = normal cost, k = alternative cost k-1 */
        alt: u8,
    },
    Activate {
        source: ObjectId,
        ability: u8,
        targets: Vec<Target>,
    },
    Attack {
        attacker: ObjectId,
        target: AttackTarget,
    },
    Block {
        blocker: ObjectId,
        attacker: ObjectId,
    },
    FinishDeclaration,
    ChooseOption(u32),
    Pick(ObjectId),
    Discard(ObjectId),
    Concede,
}

/// Concrete choices for paying an ability's non-mana costs.
#[derive(Debug, Clone, Default)]
pub struct CostPlan {
    pub taps: Vec<ObjectId>,
    pub sacs: Vec<ObjectId>,
    pub discards: Vec<ObjectId>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ActionError {
    #[error("game is over")]
    GameOver,
    #[error("player {0} is not the one to act")]
    WrongPlayer(PlayerId),
    #[error("action {0:?} is not legal now")]
    Illegal(Action),
}

impl GameState {
    // ---------- mana ----------

    /// The mana types lands matching `lands` could produce (one level deep: lands that reflect
    /// other lands are not followed).
    fn reflected_mana(
        &self,
        lands: &crate::script::Selector,
        p: PlayerId,
        src: ObjectId,
        colorless: bool,
    ) -> ManaTypeSet {
        let colors = ManaTypeSet::of(&ManaType::COLORS);
        let mut set = ManaTypeSet::default();
        for &l in &self.zones.battlefield {
            if l == src || !self.matches(lands, p, Some(src), l) {
                continue;
            }
            let f = self.face_of(l);
            for m in &f.mana_abilities {
                set = set.union(match &m.prod {
                    ManaProd::Fixed(v) => ManaTypeSet::of(v),
                    ManaProd::OneOf(s) => *s,
                    ManaProd::AnyOneColor(_)
                    | ManaProd::AnyCombination(_)
                    | ManaProd::CommanderIdentity => colors,
                    ManaProd::ChosenColor => match self.obj(l).chosen_color {
                        Some(c) => ManaTypeSet::of(&[ManaType::from_color(c)]),
                        None => ManaTypeSet::default(),
                    },
                    ManaProd::Reflect { .. } => ManaTypeSet::default(),
                    ManaProd::CombinationOf(s, _) => *s,
                    ManaProd::OneOfOrChosen(s) => match self.obj(l).chosen_color {
                        Some(c) => s.union(ManaTypeSet::of(&[ManaType::from_color(c)])),
                        None => *s,
                    },
                });
            }
            let tl = self.chars(l).types;
            for (sub, mt) in [
                ("Plains", ManaType::W),
                ("Island", ManaType::U),
                ("Swamp", ManaType::B),
                ("Mountain", ManaType::R),
                ("Forest", ManaType::G),
            ] {
                if tl.has_sub(sub) {
                    set = set.union(ManaTypeSet::of(&[mt]));
                }
            }
        }
        if !colorless {
            set = ManaTypeSet::of(
                &set.iter()
                    .filter(|t| colors.contains(*t))
                    .collect::<Vec<_>>(),
            );
        }
        set
    }

    pub fn mana_sources(&self, p: PlayerId) -> Vec<ManaSource> {
        self.mana_sources_meta(p, &[]).0
    }

    /// Mana sources for the solver, plus per-option metadata (sacrifice?, tap?).
    /// `exclude`: permanents that must not be used (e.g. the source of an ability being paid for).
    pub fn mana_sources_meta(
        &self,
        p: PlayerId,
        exclude: &[ObjectId],
    ) -> (Vec<ManaSource>, Vec<Vec<(bool, bool, u16)>>) {
        let mut out: Vec<ManaSource> = vec![];
        let mut meta: Vec<Vec<(bool, bool, u16)>> = vec![];
        let colors = ManaTypeSet::of(&ManaType::COLORS);
        let prod_slots = |prod: &ManaProd| -> Option<(Vec<OutputSlot>, bool)> {
            Some(match prod {
                ManaProd::Fixed(v) => (
                    v.iter()
                        .map(|t| OutputSlot {
                            choices: ManaTypeSet::of(&[*t]),
                        })
                        .collect(),
                    false,
                ),
                ManaProd::OneOf(s) => (vec![OutputSlot { choices: *s }], false),
                ManaProd::AnyOneColor(n) => {
                    (vec![OutputSlot { choices: colors }; *n as usize], true)
                }
                ManaProd::AnyCombination(n) => {
                    (vec![OutputSlot { choices: colors }; *n as usize], false)
                }
                // Resolved per source by the caller (needs the source's chosen color).
                ManaProd::ChosenColor | ManaProd::OneOfOrChosen(_) | ManaProd::Reflect { .. } => {
                    return None
                }
                ManaProd::CombinationOf(s, n) => {
                    (vec![OutputSlot { choices: *s }; *n as usize], false)
                }
                ManaProd::CommanderIdentity => {
                    let ids: Vec<ManaType> = self
                        .player(p)
                        .commander_identity
                        .iter()
                        .map(ManaType::from_color)
                        .collect();
                    if ids.is_empty() {
                        return None;
                    }
                    (
                        vec![OutputSlot {
                            choices: ManaTypeSet::of(&ids),
                        }],
                        false,
                    )
                }
            })
        };
        // Abilities granted by other permanents: "Tap an untapped artifact you control: Add {U}."
        let mut granted: Vec<(ObjectId, crate::behavior::ManaAbilityDef)> = vec![];
        let mut sac_granted: Vec<(ObjectId, crate::behavior::ManaAbilityDef)> = vec![];
        // Static grants: "Lands you control have '{T}: Add one mana of any color.'"
        let mut static_grants: Vec<(
            ObjectId,
            crate::script::Selector,
            crate::behavior::ManaAbilityDef,
        )> = vec![];
        for id in self.battlefield_of(p) {
            for m in &self.face_of(id).mana_abilities {
                if let Some((1, _)) = &m.tap_others {
                    granted.push((id, m.clone()));
                }
                if m.sacrifice_other.is_some() {
                    sac_granted.push((id, m.clone()));
                }
            }
            for st in &self.face_of(id).statics {
                if let crate::behavior::StaticDef::GrantMana { filter, ability } = st {
                    static_grants.push((id, filter.clone(), ability.clone()));
                }
            }
        }
        let mut boosts = vec![];
        for s in self.static_sources() {
            for st in &self.face_of(s).statics {
                if let StaticDef::ManaBoost {
                    attached,
                    filter,
                    you_only,
                    extra,
                } = st
                {
                    let c = self.obj(s).controller;
                    boosts.push((
                        Some(s),
                        c,
                        *attached,
                        filter.clone(),
                        *you_only,
                        extra.clone(),
                    ));
                }
            }
        }
        for te in &self.temp_effects {
            for st in &te.statics {
                if let StaticDef::ManaBoost {
                    filter,
                    you_only,
                    extra,
                    ..
                } = st
                {
                    let src = self.try_obj(te.source).map(|_| te.source);
                    for _ in 0..te.count {
                        boosts.push((
                            src,
                            te.controller,
                            false,
                            filter.clone(),
                            *you_only,
                            extra.clone(),
                        ));
                    }
                }
            }
        }
        let type_adders = self.zones.battlefield.iter().any(|&b| {
            self.face_of(b)
                .statics
                .iter()
                .any(|st| matches!(st, StaticDef::AddTypes { .. }))
        });
        // Color scarcity: demand from pips in hand and command zone vs. sources on the battlefield.
        // Using a scarce color for generic mana is penalized, so colors stay available.
        let mut demand = [0f64; 5];
        let mut supply = [0f64; 5];
        for &c in self.hand(p).iter().chain(
            self.zones
                .command
                .iter()
                .filter(|&&c| self.obj(c).owner == p),
        ) {
            let mc = &self.face_of(c).mana_cost;
            for col in mtg_cards::Color::ALL {
                demand[col as usize] += mc.pips(col) as f64;
            }
        }
        for id in self.battlefield_of(p) {
            for m in &self.face_of(id).mana_abilities {
                if let Some((slots, _)) = prod_slots(&m.prod) {
                    for col in mtg_cards::Color::ALL {
                        if slots
                            .iter()
                            .any(|sl| sl.choices.contains(ManaType::from_color(col)))
                        {
                            supply[col as usize] += 1.0;
                        }
                    }
                }
            }
        }
        let scarcity = |slots: &[OutputSlot]| -> f64 {
            let mut best = 0.0f64;
            for col in mtg_cards::Color::ALL {
                if slots
                    .iter()
                    .any(|sl| sl.choices.contains(ManaType::from_color(col)))
                    && demand[col as usize] > 0.0
                {
                    best = best.max(demand[col as usize] / supply[col as usize].max(1.0));
                }
            }
            0.2 * best.min(3.0)
        };
        let stripped = self.stripped();
        for id in self.battlefield_of(p).collect::<Vec<_>>() {
            if exclude.contains(&id) {
                continue;
            }
            let o = self.obj(id);
            let f = self.face_of(id);
            let creature = f.type_line.has(CardType::Creature);
            let mut options = vec![];
            let mut om = vec![];
            let own_mana: &[crate::behavior::ManaAbilityDef] = if stripped.contains(&id) {
                &[]
            } else {
                &f.mana_abilities
            };
            for (mi, m) in own_mana.iter().enumerate() {
                if m.tap_others.is_some() || m.sacrifice_other.is_some() {
                    continue;
                }
                if let Some(c) = &m.condition {
                    if !self.condition_holds(c, p, Some(id)) {
                        continue;
                    }
                }
                if m.tap && (o.tapped || (creature && self.summoning_sick(id))) {
                    continue;
                }
                let scaled;
                let chosen;
                let reflected;
                let base_prod = if let ManaProd::Reflect { lands, colorless } = &m.prod {
                    let set = self.reflected_mana(lands, p, id, *colorless);
                    if set.count() == 0 {
                        continue;
                    }
                    reflected = ManaProd::OneOf(set);
                    &reflected
                } else if let ManaProd::OneOfOrChosen(set) = &m.prod {
                    let mut s2 = *set;
                    if let Some(c) = o.chosen_color {
                        s2 = s2.union(ManaTypeSet::of(&[crate::mana::ManaType::from_color(c)]));
                    }
                    chosen = ManaProd::OneOf(s2);
                    &chosen
                } else if m.prod == ManaProd::ChosenColor {
                    match o.chosen_color {
                        Some(c) => {
                            chosen = ManaProd::Fixed(vec![crate::mana::ManaType::from_color(c)]);
                            &chosen
                        }
                        None => continue,
                    }
                } else {
                    &m.prod
                };
                let prod = match &m.scale {
                    None => base_prod,
                    Some(sc) => {
                        let n = match sc {
                            crate::behavior::ManaScale::Count(sel) => {
                                self.count_matching(sel, p, Some(id)).max(0) as u32
                            }
                            crate::behavior::ManaScale::CountersOnSelf(k) => {
                                (*o.counters.get(&CounterKind::named(k)).unwrap_or(&0)).max(0)
                                    as u32
                            }
                        };
                        if n == 0 {
                            continue;
                        }
                        scaled = base_prod.scaled(n.min(40));
                        &scaled
                    }
                };
                let Some((slots, same)) = prod_slots(prod) else {
                    continue;
                };
                if m.life > 0 && self.player(p).life <= m.life as i32 {
                    continue;
                }
                let flex: u32 = slots
                    .iter()
                    .map(|s: &OutputSlot| s.choices.count())
                    .max()
                    .unwrap_or(1);
                let sac_harm = if m.sacrifice { 2.0 } else { 0.0 };
                let sc = scarcity(&slots);
                options.push(SourceOption {
                    slots,
                    same_type: same,
                    life_cost: m.life,
                    extra_harm: 0.01 * (flex.saturating_sub(1)) as f64 + sac_harm + sc,
                    input_generic: m.input_generic,
                });
                om.push((m.sacrifice, m.tap, mi as u16 + 1));
            }
            for (gsrc, sel, m) in &static_grants {
                if self.matches(sel, p, Some(*gsrc), id)
                    && !(m.tap && (o.tapped || (creature && self.summoning_sick(id))))
                {
                    if let Some((slots, same)) = prod_slots(&m.prod) {
                        let flex: u32 = slots
                            .iter()
                            .map(|s: &OutputSlot| s.choices.count())
                            .max()
                            .unwrap_or(1);
                        options.push(SourceOption {
                            slots,
                            same_type: same,
                            life_cost: m.life,
                            extra_harm: 0.01 * (flex.saturating_sub(1)) as f64,
                            input_generic: m.input_generic,
                        });
                        om.push((m.sacrifice, m.tap, 0));
                    }
                }
            }
            // Sacrifice outlets: this permanent can be sacrificed for the outlet's mana. The
            // harm is high so it is used only when nothing else pays.
            for (gsrc, m) in &sac_granted {
                let sel = m.sacrifice_other.as_ref().unwrap();
                if self.matches(sel, p, Some(*gsrc), id) {
                    if let Some((slots, same)) = prod_slots(&m.prod) {
                        options.push(SourceOption {
                            slots,
                            same_type: same,
                            life_cost: m.life,
                            extra_harm: 6.0 + f.mana_cost.mana_value() as f64,
                            input_generic: 0,
                        });
                        om.push((true, false, 0));
                    }
                }
            }
            if !o.tapped {
                for (gsrc, m) in &granted {
                    let (_, sel) = m.tap_others.as_ref().unwrap();
                    if self.matches(sel, p, Some(*gsrc), id) {
                        if let Some((slots, same)) = prod_slots(&m.prod) {
                            options.push(SourceOption {
                                slots,
                                same_type: same,
                                life_cost: m.life,
                                extra_harm: 0.05,
                                input_generic: m.input_generic,
                            });
                            om.push((false, true, 0));
                        }
                    }
                }
            }
            // Rule 305.6: a land with a basic land type taps for that color. Lands that gained a
            // type from a static ability get the mana ability here.
            if type_adders && !o.tapped && f.type_line.has(CardType::Land) {
                let tl = self.chars(id).types;
                for (sub, mt) in [
                    ("Plains", ManaType::W),
                    ("Island", ManaType::U),
                    ("Swamp", ManaType::B),
                    ("Mountain", ManaType::R),
                    ("Forest", ManaType::G),
                ] {
                    if tl.has_sub(sub) && !f.type_line.has_sub(sub) {
                        if let Some((slots, same)) = prod_slots(&ManaProd::Fixed(vec![mt])) {
                            options.push(SourceOption {
                                slots,
                                same_type: same,
                                life_cost: 0,
                                extra_harm: 0.0,
                                input_generic: 0,
                            });
                            om.push((false, true, 0));
                        }
                    }
                }
            }
            // Mana boosts (Wild Growth, Mana Flare): extra units when this is tapped for mana.
            for (bsrc, bctrl, attached, filter, you_only, extra) in &boosts {
                let ok = if *attached {
                    bsrc.map(|s| self.obj(s).attached_to == Some(id))
                        .unwrap_or(false)
                } else {
                    (!*you_only || *bctrl == p) && self.matches(filter, *bctrl, *bsrc, id)
                };
                if !ok {
                    continue;
                }
                if extra == "same" {
                    // One more of the type produced: split one-unit options with a choice of
                    // types into one option per type, then double that unit.
                    let mut new_opts = vec![];
                    let mut new_om = vec![];
                    for (opt, m) in options.drain(..).zip(om.drain(..)) {
                        if m.1 && opt.slots.len() == 1 && !opt.same_type {
                            for t in opt.slots[0].choices.iter() {
                                let mut o2 = opt.clone();
                                let one = OutputSlot {
                                    choices: ManaTypeSet::of(&[t]),
                                };
                                o2.slots = vec![one.clone(), one];
                                new_opts.push(o2);
                                new_om.push(m);
                            }
                        } else {
                            new_opts.push(opt);
                            new_om.push(m);
                        }
                    }
                    options = new_opts;
                    om = new_om;
                    continue;
                }
                for (opt, (_, tap, _)) in options.iter_mut().zip(om.iter()) {
                    if !*tap {
                        continue;
                    }
                    match extra.as_str() {
                        "chosen" => {
                            if let Some(c) = bsrc.and_then(|s| self.obj(s).chosen_color) {
                                opt.slots.push(OutputSlot {
                                    choices: ManaTypeSet::of(&[ManaType::from_color(c)]),
                                });
                            }
                        }
                        letters => {
                            for l in letters.split_whitespace() {
                                if let Some(t) = ManaType::from_letter(l) {
                                    opt.slots.push(OutputSlot {
                                        choices: ManaTypeSet::of(&[t]),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            // Convoke: tap an untapped creature for {1} or one mana of its color.
            if self.convoke_ctx.get() && creature && !o.tapped && o.controller == p {
                let c = self.chars(id);
                let mut set = ManaTypeSet::of(&[ManaType::C]);
                for col in c.colors.iter() {
                    set = set.union(ManaTypeSet::of(&[ManaType::from_color(col)]));
                }
                options.push(SourceOption {
                    slots: vec![OutputSlot { choices: set }],
                    same_type: false,
                    life_cost: 0,
                    extra_harm: 2.0,
                    input_generic: 0,
                });
                om.push((false, true, 0));
            }
            if options.is_empty() {
                continue;
            }
            let base = if creature {
                2.5
            } else if f.type_line.has(CardType::Land) {
                1.0
            } else {
                1.2
            };
            out.push(ManaSource {
                id: id.0,
                options,
                base_harm: base,
                snow: f.type_line.has_super(Supertype::Snow),
            });
            meta.push(om);
        }
        (out, meta)
    }

    /// Mana to pay for each creature attacking `t` (Ghostly Prison, Propaganda).
    pub fn attack_tax(&self, t: AttackTarget) -> u32 {
        let defender = match t {
            AttackTarget::Player(q) => q,
            AttackTarget::Planeswalker(o) => self.obj(o).controller,
        };
        let mut n = 0;
        for s in self.static_sources() {
            if self.obj(s).controller != defender {
                continue;
            }
            for st in &self.face_of(s).statics {
                if let crate::behavior::StaticDef::AttackTax {
                    n: k,
                    you,
                    planeswalkers,
                } = st
                {
                    let applies = match t {
                        AttackTarget::Player(_) => *you,
                        AttackTarget::Planeswalker(_) => *planeswalkers,
                    };
                    if applies {
                        n += k;
                    }
                }
            }
        }
        n
    }

    /// A static ability forces this creature to attack each combat if able.
    pub(crate) fn forced_to_attack(&self, id: ObjectId) -> bool {
        self.static_sources().into_iter().any(|s| {
            self.face_of(s).statics.iter().any(|st| match st {
                StaticDef::MustAttack(scope) => self.in_scope_pub(scope, s, id),
                _ => false,
            })
        })
    }

    /// "Can't cast" restrictions that apply to `p` right now: (source, spell filter).
    pub(crate) fn cast_bans(&self, p: PlayerId) -> Vec<(ObjectId, crate::script::Selector)> {
        let mut out = vec![];
        for s in self.static_sources() {
            let ctrl = self.obj(s).controller;
            for st in &self.face_of(s).statics {
                let crate::behavior::StaticDef::CantCast {
                    filter,
                    caster,
                    your_turn,
                    not_own_turn,
                    limit,
                } = st
                else {
                    continue;
                };
                let who_ok = match caster {
                    crate::script::Who::You => p == ctrl,
                    crate::script::Who::Opponents => p != ctrl,
                    crate::script::Who::Any => true,
                };
                if !who_ok
                    || (*your_turn && self.turn.active != ctrl)
                    || (*not_own_turn && self.turn.active == p)
                {
                    continue;
                }
                if let Some(n) = limit {
                    if self.player(p).spells_cast_this_turn < *n {
                        continue;
                    }
                }
                out.push((s, filter.clone()));
            }
        }
        out
    }

    fn alt_exile_choice(
        &self,
        p: PlayerId,
        card: ObjectId,
        sel: &crate::script::Selector,
    ) -> Option<ObjectId> {
        self.hand(p)
            .iter()
            .copied()
            .filter(|&c| c != card && self.matches(sel, p, Some(card), c))
            .min_by_key(|&c| self.face_of(c).mana_cost.mana_value())
    }

    /// The `n` permanents of `p` matching `sel` with the lowest mana value (fixed rule), or
    /// fewer if there are not enough.
    fn alt_perm_choices(
        &self,
        p: PlayerId,
        card: ObjectId,
        sel: &crate::script::Selector,
        n: u32,
    ) -> Vec<ObjectId> {
        let mut v: Vec<ObjectId> = self
            .battlefield_of(p)
            .filter(|&c| self.matches(sel, p, Some(card), c))
            .collect();
        v.sort_by_key(|&c| (self.face_of(c).mana_cost.mana_value(), c.0));
        v.truncate(n as usize);
        v
    }

    /// Non-mana parts of an alternative cost (life, exiling a card, sacrificing) can be paid.
    fn alt_extras_payable(&self, p: PlayerId, card: ObjectId, ac: &crate::script::AltCost) -> bool {
        (ac.life == 0 || self.player(p).life > ac.life as i32)
            && ac
                .exile_from_hand
                .as_ref()
                .map(|s| self.alt_exile_choice(p, card, s).is_some())
                .unwrap_or(true)
            && ac
                .sacrifice
                .as_ref()
                .map(|s| {
                    let n = ac.sacrifice_n.max(1);
                    self.alt_perm_choices(p, card, s, n).len() == n as usize
                })
                .unwrap_or(true)
            && ac
                .return_to_hand
                .as_ref()
                .map(|(n, s)| self.alt_perm_choices(p, card, s, *n).len() == *n as usize)
                .unwrap_or(true)
            && ac
                .discard
                .as_ref()
                .map(|(n, s)| self.alt_hand_choices(p, card, s, *n).len() == *n as usize)
                .unwrap_or(true)
            && ac
                .exile_from_graveyard
                .as_ref()
                .map(|(n, s)| self.alt_grave_choices(p, card, s, *n).len() == *n as usize)
                .unwrap_or(true)
    }

    /// The `n` other cards in `p`'s hand matching `sel` with the lowest mana value.
    fn alt_hand_choices(
        &self,
        p: PlayerId,
        card: ObjectId,
        sel: &crate::script::Selector,
        n: u32,
    ) -> Vec<ObjectId> {
        let mut v: Vec<ObjectId> = self
            .hand(p)
            .iter()
            .copied()
            .filter(|&c| c != card && self.matches(sel, p, Some(card), c))
            .collect();
        v.sort_by_key(|&c| (self.face_of(c).mana_cost.mana_value(), c.0));
        v.truncate(n as usize);
        v
    }

    /// The `n` cards in `p`'s graveyard matching `sel` with the lowest mana value.
    fn alt_grave_choices(
        &self,
        p: PlayerId,
        card: ObjectId,
        sel: &crate::script::Selector,
        n: u32,
    ) -> Vec<ObjectId> {
        let mut v: Vec<ObjectId> = self.zones.graveyard[p as usize]
            .iter()
            .copied()
            .filter(|&c| c != card && self.matches(sel, p, Some(card), c))
            .collect();
        v.sort_by_key(|&c| (self.face_of(c).mana_cost.mana_value(), c.0));
        v.truncate(n as usize);
        v
    }

    fn pay_alt_extras(&mut self, p: PlayerId, card: ObjectId, ac: &crate::script::AltCost) {
        if ac.life > 0 {
            self.change_life(p, -(ac.life as i32), "paid life");
        }
        if let Some(s) = &ac.exile_from_hand {
            if let Some(c) = self.alt_exile_choice(p, card, s) {
                self.move_to(c, Zone::Exile, false);
            }
        }
        if let Some(s) = &ac.sacrifice {
            for c in self.alt_perm_choices(p, card, s, ac.sacrifice_n.max(1)) {
                let lki = (
                    self.chars(c).power,
                    self.face_of(c).mana_cost.mana_value(),
                    self.chars(c).toughness,
                );
                self.obj_mut(card).sac_lki.push(lki);
                let owner = self.obj(c).owner;
                self.move_to(c, Zone::Graveyard(owner), false);
            }
        }
        if let Some((n, s)) = &ac.discard {
            for c in self.alt_hand_choices(p, card, s, *n) {
                let name = self.name(c);
                self.discard_move(c, p);
                self.emit(EventKind::Discard {
                    player: p,
                    card: c,
                    name,
                });
            }
        }
        if let Some((n, s)) = &ac.exile_from_graveyard {
            for c in self.alt_grave_choices(p, card, s, *n) {
                self.move_to(c, Zone::Exile, false);
            }
        }
        if let Some((n, s)) = &ac.return_to_hand {
            for c in self.alt_perm_choices(p, card, s, *n) {
                let owner = self.obj(c).owner;
                self.move_to(c, Zone::Hand(owner), false);
            }
        }
    }

    /// Run `f` with convoke payment (untapped creatures as mana sources) on or off.
    pub(crate) fn with_convoke<T>(&self, on: bool, f: impl FnOnce() -> T) -> T {
        let prev = self.convoke_ctx.replace(on);
        let r = f();
        self.convoke_ctx.set(prev);
        r
    }

    pub fn find_payment(&self, p: PlayerId, cost: &ManaCost) -> Option<mana::Payment> {
        self.find_payment_excluding(p, cost, &[])
    }

    pub fn find_payment_excluding(
        &self,
        p: PlayerId,
        cost: &ManaCost,
        exclude: &[ObjectId],
    ) -> Option<mana::Payment> {
        let sources = self.mana_sources_meta(p, exclude).0;
        let avail: usize = self.player(p).pool.len()
            + sources
                .iter()
                .map(|s| s.options.iter().map(|o| o.slots.len()).max().unwrap_or(0))
                .sum::<usize>();
        let min_units = cost
            .symbols
            .iter()
            .filter(|s| {
                !matches!(
                    s,
                    mtg_cards::ManaSymbol::Phyrexian(_)
                        | mtg_cards::ManaSymbol::HybridPhyrexian(..)
                        | mtg_cards::ManaSymbol::X
                )
            })
            .map(|s| match s {
                mtg_cards::ManaSymbol::Generic(n) => *n as usize,
                _ => 1,
            })
            .sum::<usize>();
        if avail < min_units {
            return None;
        }
        mana::solve(&mana::SolveRequest {
            cost,
            pool: &self.player(p).pool,
            sources: &sources,
            life: self.player(p).life as i64,
            allow_phyrexian_life: true,
            node_budget: self.config.caps.solver_nodes,
        })
    }

    /// Total mana units potentially available (pool + untapped sources), ignoring colors.
    /// Sacrifice-outlet options (sacrifice another permanent, no tap) are not counted.
    pub fn mana_available(&self, p: PlayerId) -> u32 {
        let (srcs, meta) = self.mana_sources_meta(p, &[]);
        (self.player(p).pool.len()
            + srcs
                .iter()
                .zip(meta.iter())
                .map(|(s, m)| {
                    s.options
                        .iter()
                        .zip(m.iter())
                        .filter(|(_, (sac, tap, _))| !(*sac && !*tap))
                        .map(|(o, _)| o.slots.len())
                        .max()
                        .unwrap_or(0)
                })
                .sum::<usize>()) as u32
    }

    pub(crate) fn pay(&mut self, p: PlayerId, pay: &mana::Payment) {
        self.pay_excluding(p, pay, &[])
    }

    pub(crate) fn pay_excluding(&mut self, p: PlayerId, pay: &mana::Payment, exclude: &[ObjectId]) {
        let (srcs, meta) = self.mana_sources_meta(p, exclude);
        let mut sources = vec![];
        let mut produced = vec![];
        let mut sacrifice = vec![];
        for a in &pay.activations {
            let id = ObjectId(a.source);
            let (sac, tap, side) = srcs
                .iter()
                .position(|s| s.id == a.source)
                .and_then(|i| meta[i].get(a.option).copied())
                .unwrap_or((false, true, 0));
            if side > 0 {
                // Side effects of the mana ability ("Add {C}. You gain 1 life.").
                let sides = self.face_of(id).mana_abilities[side as usize - 1]
                    .side
                    .clone();
                for sd in sides {
                    match sd {
                        crate::behavior::ManaSide::GainLife(n) => {
                            self.change_life(p, n, "gained life")
                        }
                        crate::behavior::ManaSide::SelfCounters(k, n) => {
                            let kind = CounterKind::named(&k);
                            let n = self.modified_quantity(id, Some(kind), n);
                            *self.obj_mut(id).counters.entry(kind).or_insert(0) += n;
                        }
                    }
                }
            }
            if tap {
                self.tap_permanent(id);
            }
            if sac {
                sacrifice.push(id);
            }
            sources.push(id);
            let snow = self.face_of(id).type_line.has_super(Supertype::Snow);
            for t in &a.produced {
                self.player_mut(p).pool.add(*t, snow);
                produced.push(format!("{t:?}"));
            }
        }
        // Remove spent units from the pool.
        for u in &pay.spent {
            let pool = &mut self.player_mut(p).pool;
            if let Some(i) = pool.units.iter().position(|x| x == u) {
                pool.units.remove(i);
            } else if let Some(i) = pool.units.iter().position(|x| x.ty == u.ty) {
                pool.units.remove(i);
            }
        }
        for id in sacrifice {
            let owner = self.obj(id).owner;
            self.move_to(id, Zone::Graveyard(owner), false);
        }
        let life = pay.phyrexian_life + pay.ability_life;
        if life > 0 {
            self.change_life(p, -(life as i32), "paid life");
        }
        self.emit(EventKind::ManaPaid {
            player: p,
            sources,
            produced,
            life,
            budget_hit: pay.budget_hit,
        });
        if pay.budget_hit {
            self.warn("mana solver node budget hit; payment may not be least-harm".into());
        }
    }

    // ---------- casting ----------

    pub fn summoning_sick(&self, id: ObjectId) -> bool {
        let o = self.obj(id);
        o.controlled_since >= self.turn.number && !self.has_kw(id, Keyword::Haste)
    }

    fn can_sorcery_speed(&self, p: PlayerId) -> bool {
        self.turn.active == p && self.turn.step.is_main() && self.zones.stack.is_empty()
    }

    /// Total cost of casting `card` with `face` and X.
    pub fn spell_cost(&self, p: PlayerId, card: ObjectId, face: u8, x: u32) -> ManaCost {
        self.spell_cost_alt(p, card, face, x, 0)
    }

    pub fn spell_cost_alt(
        &self,
        _p: PlayerId,
        card: ObjectId,
        face: u8,
        x: u32,
        alt: u8,
    ) -> ManaCost {
        let o = self.obj(card);
        let d = &self.defs[o.def as usize];
        let base = match (o.zone, &d.faces[face as usize].flashback, alt) {
            (_, _, k) if k > 0 => d.faces[face as usize].alt_costs[(k - 1) as usize]
                .cost
                .with_x(x),
            (Zone::Graveyard(_), Some(fb), _) => fb.with_x(x),
            _ => d.faces[face as usize].mana_cost.with_x(x),
        };
        let base = base.plus(&self.kx_spell_tax(o.controller, card, face));
        let mut cost = self.apply_cost_reductions(o.controller, card, face, base);
        if o.zone == Zone::Command {
            if let Some((owner, idx)) = o.commander {
                cost = cost.plus_generic(2 * self.player(owner).commander_casts[idx as usize]);
            }
        }
        cost
    }

    fn aura_targets(&self, p: PlayerId, card: ObjectId, face: u8) -> Vec<Target> {
        let d = self.def_of(card);
        let Some(filter) = &d.faces[face as usize].enchant else {
            return vec![];
        };
        self.zones
            .battlefield
            .iter()
            .copied()
            .filter(|&t| {
                let tf = self.face_of(t);
                let types_ok =
                    filter.types.is_empty() || filter.types.iter().any(|ty| tf.type_line.has(*ty));
                let ctrl_ok = !filter.you_control || self.obj(t).controller == p;
                let sel_ok = filter
                    .sel
                    .as_ref()
                    .map(|s| self.matches(s, p, Some(card), t))
                    .unwrap_or(true);
                types_ok
                    && ctrl_ok
                    && sel_ok
                    && self.can_target(p, t)
                    && !self.kx_protected(t, Some(card))
            })
            .map(Target::Object)
            .collect()
    }

    pub fn can_target(&self, p: PlayerId, t: ObjectId) -> bool {
        let c = self.chars(t);
        if c.keywords.has(Keyword::Shroud) {
            return false;
        }
        if c.keywords.has(Keyword::Hexproof) && c.controller != p {
            return false;
        }
        true
    }

    fn cast_actions(&self, p: PlayerId, out: &mut Vec<Action>) {
        let mut candidates: Vec<ObjectId> = self.hand(p).to_vec();
        candidates.extend(
            self.zones
                .command
                .iter()
                .copied()
                .filter(|&c| self.obj(c).owner == p && self.obj(c).commander.is_some()),
        );
        // Flashback: cast from your graveyard.
        candidates.extend(
            self.zones.graveyard[p as usize]
                .iter()
                .copied()
                .filter(|&c| self.face_of(c).flashback.is_some()),
        );
        // Madness: discarded into exile, castable now for the madness cost.
        candidates.extend(
            self.zones
                .exile
                .iter()
                .copied()
                .filter(|&c| self.obj(c).madness_window && self.obj(c).owner == p),
        );
        // Spells from other zones by permission (top of library); graveyard spells only via
        // flashback, so a graveyard card is never cast for its normal cost by accident.
        for (c, _, spells) in self.extra_playable(p) {
            if let Some(sel) = spells {
                if self.obj(c).zone != Zone::Graveyard(p)
                    && !candidates.contains(&c)
                    && self.matches(&sel, p, None, c)
                {
                    candidates.push(c);
                }
            }
        }
        let sorcery_ok = self.can_sorcery_speed(p);
        let avail = self.mana_available(p);
        let flash_for: Vec<(ObjectId, crate::script::Selector)> = if sorcery_ok {
            vec![]
        } else {
            self.static_sources()
                .into_iter()
                .filter(|&s| self.obj(s).controller == p)
                .flat_map(|s| {
                    self.face_of(s)
                        .statics
                        .iter()
                        .filter_map(move |st| match st {
                            crate::behavior::StaticDef::FlashFor(sel) => Some((s, sel.clone())),
                            _ => None,
                        })
                })
                .collect()
        };
        let bans = self.cast_bans(p);
        for card in candidates {
            if bans
                .iter()
                .any(|(s, sel)| self.matches(sel, self.obj(*s).controller, Some(*s), card))
            {
                continue;
            }
            let d = self.def_of(card);
            for face in d.playable_faces() {
                let f = &d.faces[face as usize];
                if f.type_line.has(CardType::Land) || !f.mana_cost.exists {
                    continue;
                }
                let madness_now = self.obj(card).madness_window;
                let instant = madness_now
                    || f.type_line.has(CardType::Instant)
                    || f.keywords.has(Keyword::Flash)
                    || flash_for
                        .iter()
                        .any(|(s, sel)| self.matches(sel, p, Some(*s), card));
                if !instant && !sorcery_ok {
                    continue;
                }
                if f.type_line.has_sub("Aura") && f.enchant.is_none() {
                    continue;
                }
                if let Some(ec) = &f.extra_cost {
                    if !self.alt_extras_payable(p, card, ec) {
                        continue;
                    }
                }
                let base_mv = (0..=f.alt_costs.len() as u8)
                    .map(|alt| self.spell_cost_alt(p, card, face, 0, alt).mana_value())
                    .min()
                    .unwrap_or(0);
                let avail = if f.convoke {
                    self.with_convoke(true, || self.mana_available(p))
                } else {
                    avail
                };
                if base_mv > avail {
                    continue;
                }
                let xs: Vec<u32> = if f.mana_cost.x_count() > 0 {
                    let xc = f.mana_cost.x_count();
                    (0..=((avail - base_mv) / xc).min(20)).collect()
                } else {
                    vec![0]
                };
                // Normal cost plus alternative costs whose conditions hold (not from the graveyard).
                let mut alts: Vec<u8> = vec![0];
                if self.obj(card).zone != Zone::Graveyard(p) {
                    for (k, ac) in f.alt_costs.iter().enumerate() {
                        if ac
                            .condition
                            .as_ref()
                            .map(|c| self.condition_holds(c, p, None))
                            .unwrap_or(true)
                            && self.alt_extras_payable(p, card, ac)
                        {
                            alts.push(k as u8 + 1);
                        }
                    }
                }
                // The madness cost only for a card in its madness window, and only that cost.
                alts.retain(|&a| {
                    let is_madness = a > 0 && f.alt_costs[(a - 1) as usize].label == "madness";
                    is_madness == madness_now
                });
                for alt in alts {
                    if alt > 0
                        && !sorcery_ok
                        && f.alt_costs[(alt - 1) as usize].label == crate::kwext::FACE_DOWN_ALT
                    {
                        continue; // a face-down creature spell has no flash
                    }
                    let spell = if alt > 0 {
                        f.alt_costs[(alt - 1) as usize]
                            .spell
                            .as_ref()
                            .or(f.spell.as_ref())
                    } else {
                        f.spell.as_ref()
                    };
                    // (mode, target sets) pairs
                    let mut mode_targets: Vec<(u8, Vec<Vec<Target>>)> = vec![];
                    if f.type_line.has_sub("Aura") {
                        mode_targets.push((
                            0,
                            self.aura_targets(p, card, face)
                                .into_iter()
                                .map(|t| vec![t])
                                .collect(),
                        ));
                    } else if let Some(sp) = spell {
                        if sp.modes.is_empty() {
                            mode_targets.push((
                                0,
                                if sp.targets.is_empty() {
                                    vec![vec![]]
                                } else {
                                    self.target_combos(p, &sp.targets, Some(card))
                                },
                            ));
                        } else {
                            for (mi, (specs, _)) in sp.modes.iter().enumerate() {
                                mode_targets.push((
                                    mi as u8,
                                    if specs.is_empty() {
                                        vec![vec![]]
                                    } else {
                                        self.target_combos(p, specs, Some(card))
                                    },
                                ));
                            }
                        }
                    } else {
                        mode_targets.push((0, vec![vec![]]));
                    }
                    mode_targets.retain(|(_, t)| !t.is_empty());
                    if mode_targets.is_empty() {
                        continue;
                    }
                    let xs_here: Vec<u32> = if alt > 0 { vec![0] } else { xs.clone() };
                    for x in xs_here {
                        let cost = self.spell_cost_alt(p, card, face, x, alt);
                        if self
                            .with_convoke(f.convoke, || self.find_payment(p, &cost))
                            .is_none()
                        {
                            // Larger X will not be payable either.
                            break;
                        }
                        for (mode, sets) in &mode_targets {
                            for t in sets {
                                out.push(Action::Cast {
                                    card,
                                    face,
                                    x,
                                    targets: t.clone(),
                                    mode: *mode,
                                    alt,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    /// Play permissions from statics of permanents `p` controls: (zone, lands, spell filter).
    fn play_permissions(
        &self,
        p: PlayerId,
    ) -> Vec<(String, bool, Option<crate::script::Selector>)> {
        let mut v = vec![];
        for id in self.battlefield_of(p) {
            for st in &self.face_of(id).statics {
                if let StaticDef::MayPlayFrom {
                    zone,
                    lands,
                    spells,
                } = st
                {
                    v.push((zone.clone(), *lands, spells.clone()));
                }
            }
        }
        v
    }

    /// Cards `p` may play from zones other than the hand: (card, lands allowed, spell filter).
    fn extra_playable(
        &self,
        p: PlayerId,
    ) -> Vec<(ObjectId, bool, Option<crate::script::Selector>)> {
        let mut out = vec![];
        for (zone, lands, spells) in self.play_permissions(p) {
            let cards: Vec<ObjectId> = match zone.as_str() {
                "graveyard" => self.zones.graveyard[p as usize].clone(),
                "library_top" => self.zones.library[p as usize]
                    .first()
                    .copied()
                    .into_iter()
                    .collect(),
                _ => vec![],
            };
            for c in cards {
                out.push((c, lands, spells.clone()));
            }
        }
        out
    }

    /// Land plays allowed this turn, including additional plays from static abilities.
    pub fn land_plays_allowed(&self, p: PlayerId) -> u32 {
        let mut n = self.player(p).land_plays_allowed;
        for s in self.static_sources() {
            for st in &self.face_of(s).statics {
                if let crate::behavior::StaticDef::ExtraLandPlays { n: k, all } = st {
                    if *all || self.obj(s).controller == p {
                        n += k;
                    }
                }
            }
        }
        n
    }

    fn land_actions(&self, p: PlayerId, out: &mut Vec<Action>) {
        if !self.can_sorcery_speed(p) {
            return;
        }
        if self.player(p).lands_played >= self.land_plays_allowed(p) {
            return;
        }
        let mut cards: Vec<ObjectId> = self.hand(p).to_vec();
        for (c, lands, _) in self.extra_playable(p) {
            if lands && !cards.contains(&c) {
                cards.push(c);
            }
        }
        for card in cards {
            let d = self.def_of(card);
            for face in d.playable_faces() {
                if d.faces[face as usize].type_line.has(CardType::Land) {
                    out.push(Action::PlayLand { card, face });
                }
            }
        }
    }

    /// Can the non-mana costs of an ability be paid now? Returns the permanents to tap and
    /// sacrifice and the cards to discard. Choices of which permanents/cards pay a cost are made
    /// by a fixed rule (least valuable first); compiled cards with such costs are tier B.
    pub(crate) fn ability_costs_ok(
        &self,
        p: PlayerId,
        src: ObjectId,
        a: &crate::script::AbilityDef,
    ) -> Option<CostPlan> {
        let o = self.obj(src);
        if a.cost.tap && (o.tapped || (self.is_creature(src) && self.summoning_sick(src))) {
            return None;
        }
        if a.cost.pay_life > 0 && self.player(p).life < a.cost.pay_life as i32 {
            return None;
        }
        if a.cost.pay_energy > 0
            && *self.player(p).counters.get("ENERGY").unwrap_or(&0) < a.cost.pay_energy
        {
            return None;
        }
        if a.cost.untap_self && !o.tapped {
            return None;
        }
        if let Some(c) = &a.cost.activate_if {
            if !self.condition_holds(c, p, Some(src)) {
                return None;
            }
        }
        if !a.cost.steps.is_empty() {
            let s = self.turn.step;
            if !a.cost.steps.iter().any(|(lo, hi)| *lo <= s && s <= *hi) {
                return None;
            }
        }
        if let Some((kind, n)) = &a.cost.remove_counters {
            if *o.counters.get(&CounterKind::named(kind)).unwrap_or(&0) < *n as i32 {
                return None;
            }
        }
        if let Some((n, sel)) = &a.cost.exile_from_graveyard {
            let have = self.zones.graveyard[p as usize]
                .iter()
                .filter(|&&c| c != src && self.matches(sel, p, Some(src), c))
                .count();
            if have < *n as usize {
                return None;
            }
        }
        if let Some(lim) = a.cost.per_turn_limit {
            let h = crate::rng::fnv1a64(a.text.split(" — ").next().unwrap_or(""));
            let used = o
                .ability_uses
                .iter()
                .find(|u| u.0 == h && u.1 == self.turn.number)
                .map(|u| u.2)
                .unwrap_or(0);
            if used >= lim {
                return None;
            }
        }
        if let Some(l) = a.cost.loyalty {
            if o.zone != Zone::Battlefield
                || o.loyalty_turn == self.turn.number
                || !self.can_sorcery_speed(p)
            {
                return None;
            }
            let cur = *o.counters.get(&CounterKind::Loyalty).unwrap_or(&0);
            if cur + l < 0 {
                return None;
            }
        }
        if a.cost.remove_plus_counters > 0
            && (*o.counters.get(&CounterKind::PlusOne).unwrap_or(&0) as u32)
                < a.cost.remove_plus_counters
        {
            return None;
        }
        let value = |id: ObjectId| -> (bool, u32, i32, ObjectId) {
            let f = self.face_of(id);
            (
                !self.obj(id).is_token,
                f.mana_cost.mana_value(),
                if f.type_line.has(CardType::Creature) {
                    self.chars(id).power
                } else {
                    0
                },
                id,
            )
        };
        let mut plan = CostPlan::default();
        if let Some((n, sel)) = &a.cost.tap_others {
            let mut cands: Vec<ObjectId> = self
                .battlefield_of(p)
                .filter(|&id| {
                    id != src && !self.obj(id).tapped && self.matches(sel, p, Some(src), id)
                })
                .collect();
            cands.sort_by_key(|&id| (!self.face_of(id).mana_abilities.is_empty(), id));
            if cands.len() < *n as usize {
                return None;
            }
            plan.taps = cands[..*n as usize].to_vec();
        }
        if a.cost.station {
            // Fixed rule: the untapped creature with the greatest power.
            let best = self
                .battlefield_of(p)
                .filter(|&id| id != src && self.is_creature(id) && !self.obj(id).tapped)
                .max_by_key(|&id| (self.chars(id).power, std::cmp::Reverse(id.0)))?;
            plan.taps = vec![best];
        }
        if let Some(need) = a.cost.crew {
            // Crew with the weakest creatures that reach the total (non-attackers first).
            let mut cands: Vec<(i32, ObjectId)> = self
                .battlefield_of(p)
                .filter(|&id| id != src && self.is_creature(id) && !self.obj(id).tapped)
                .map(|id| (self.chars(id).power.max(0), id))
                .filter(|x| x.0 > 0)
                .collect();
            cands.sort();
            let mut sum = 0;
            let mut chosen = vec![];
            // Prefer a single creature that covers the requirement exactly or nearly.
            if let Some(&(pw, id)) = cands.iter().find(|x| x.0 >= need as i32) {
                chosen.push(id);
                sum = pw;
            } else {
                for &(pw, id) in cands.iter().rev() {
                    if sum >= need as i32 {
                        break;
                    }
                    chosen.push(id);
                    sum += pw;
                }
            }
            if sum < need as i32 {
                return None;
            }
            plan.taps.extend(chosen);
        }
        if let Some((n, sel)) = &a.cost.sacrifice_other {
            let mut cands: Vec<ObjectId> = self
                .battlefield_of(p)
                .filter(|&id| {
                    id != src
                        && self.matches(sel, p, Some(src), id)
                        && self.obj(id).commander.is_none()
                })
                .collect();
            cands.sort_by_key(|&id| value(id));
            if cands.len() < *n as usize {
                return None;
            }
            plan.sacs = cands[..*n as usize].to_vec();
        }
        if a.cost.discard_cards > 0 {
            let mut cands: Vec<ObjectId> = self
                .hand(p)
                .iter()
                .copied()
                .filter(|&c| {
                    c != src
                        && a.cost
                            .discard_filter
                            .as_ref()
                            .map(|f| self.matches_base(f, p, Some(src), c))
                            .unwrap_or(true)
                })
                .collect();
            // Discard the most expensive card first (least likely to be cast soon).
            cands.sort_by_key(|&c| (std::cmp::Reverse(self.face_of(c).mana_cost.mana_value()), c));
            if cands.len() < a.cost.discard_cards as usize {
                return None;
            }
            plan.discards = cands[..a.cost.discard_cards as usize].to_vec();
        }
        if let Some(m) = &a.cost.mana {
            let mut excl = plan.taps.clone();
            excl.extend(plan.sacs.iter().copied());
            if a.cost.tap || a.cost.sacrifice_self {
                excl.push(src);
            }
            self.find_payment_excluding(p, m, &excl)?;
        }
        Some(plan)
    }

    /// The permanent's activated abilities: its own, then ones granted by static abilities.
    pub fn activated_of(&self, id: ObjectId) -> Vec<ActivatedDef> {
        // A permanent that lost all abilities keeps only granted ones (indices stay stable:
        // its own abilities are listed but not offered; see `ability_offered`).
        let mut v = self.face_of(id).activated.clone();
        if self.obj(id).zone == Zone::Battlefield {
            for s in self.static_sources() {
                for st in &self.face_of(s).statics {
                    if let StaticDef::GrantAbility { scope, ability } = st {
                        if self.in_scope_pub(scope, s, id) {
                            v.push(ActivatedDef::Ability((**ability).clone()));
                        }
                    }
                }
            }
        }
        self.kx_extra_activated(id, &mut v);
        v
    }

    fn activate_actions(&self, p: PlayerId, out: &mut Vec<Action>) {
        let sorcery_ok = self.can_sorcery_speed(p);
        // Abilities that work from the hand (cycling).
        for &card in self.hand(p) {
            for (i, a) in self.face_of(card).activated.iter().enumerate() {
                if let ActivatedDef::Ability(ab) = a {
                    if ab.zone == crate::script::AbilityZone::Hand
                        && (!ab.sorcery_speed || sorcery_ok)
                        && self.ability_costs_ok(p, card, ab).is_some()
                    {
                        let combos = if ab.targets.is_empty() {
                            vec![vec![]]
                        } else {
                            self.target_combos(p, &ab.targets, Some(card))
                        };
                        for t in combos {
                            out.push(Action::Activate {
                                source: card,
                                ability: i as u8,
                                targets: t,
                            });
                        }
                    }
                }
            }
        }
        // Abilities that work from the graveyard (unearth-like returns, flashback-like abilities).
        for &card in &self.zones.graveyard[p as usize] {
            for (i, a) in self.face_of(card).activated.iter().enumerate() {
                if let ActivatedDef::Ability(ab) = a {
                    if ab.zone == crate::script::AbilityZone::Graveyard
                        && (!ab.sorcery_speed || sorcery_ok)
                        && self.ability_costs_ok(p, card, ab).is_some()
                    {
                        let combos = if ab.targets.is_empty() {
                            vec![vec![]]
                        } else {
                            self.target_combos(p, &ab.targets, Some(card))
                        };
                        for t in combos {
                            out.push(Action::Activate {
                                source: card,
                                ability: i as u8,
                                targets: t,
                            });
                        }
                    }
                }
            }
        }
        let stripped = self.stripped();
        for src in self.battlefield_of(p).collect::<Vec<_>>() {
            let own = self.face_of(src).activated.len();
            for (i, a) in self.activated_of(src).iter().enumerate() {
                if i < own && stripped.contains(&src) {
                    continue; // lost all abilities
                }
                match a {
                    ActivatedDef::Ability(ab) => {
                        if ab.zone != crate::script::AbilityZone::Battlefield
                            || (ab.sorcery_speed && !sorcery_ok)
                            || self.ability_costs_ok(p, src, ab).is_none()
                        {
                            continue;
                        }
                        let combos = if ab.targets.is_empty() {
                            vec![vec![]]
                        } else {
                            self.target_combos(p, &ab.targets, Some(src))
                        };
                        for t in combos {
                            out.push(Action::Activate {
                                source: src,
                                ability: i as u8,
                                targets: t,
                            });
                        }
                    }
                    ActivatedDef::Equip { cost } => {
                        if !sorcery_ok || self.find_payment(p, cost).is_none() {
                            continue;
                        }
                        for t in self.battlefield_of(p).collect::<Vec<_>>() {
                            if t != src
                                && self.is_creature(t)
                                && self.obj(src).attached_to != Some(t)
                                && self.can_target(p, t)
                                && !self.kx_protected(t, Some(src))
                            {
                                out.push(Action::Activate {
                                    source: src,
                                    ability: i as u8,
                                    targets: vec![Target::Object(t)],
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    /// All legal actions for the pending decision (empty if the game is over).
    pub fn legal_actions(&self) -> Vec<Action> {
        let mut out = vec![];
        match &self.pending {
            Pending::None | Pending::GameOver => {}
            Pending::Mulligan { player } => {
                out.push(Action::Keep);
                if self.player(*player).mulligans < self.config.max_mulligans {
                    out.push(Action::Mulligan);
                }
            }
            Pending::Bottom { player, .. } => {
                for &c in self.hand(*player) {
                    out.push(Action::Bottom(c));
                }
            }
            Pending::Priority { player } => {
                let p = *player;
                out.push(Action::PassPriority);
                self.land_actions(p, &mut out);
                self.cast_actions(p, &mut out);
                self.activate_actions(p, &mut out);
            }
            Pending::DeclareAttackers { player } => {
                let combat = self.combat.as_ref().unwrap();
                let targets: Vec<AttackTarget> = self
                    .attack_targets(*player)
                    .into_iter()
                    .filter(|t| {
                        let tax = self.attack_tax(*t);
                        tax == 0
                            || self
                                .find_payment(*player, &ManaCost::generic(tax))
                                .is_some()
                    })
                    .collect();
                // Creatures that must attack, while some attack is still possible (an
                // unpayable attack tax means it is not able to).
                let must_missing = !targets.is_empty()
                    && self.potential_attackers(*player).into_iter().any(|id| {
                        (self.face_of(id).must_attack || self.forced_to_attack(id))
                            && !combat.attackers.iter().any(|a| a.id == id)
                    });
                if !must_missing {
                    out.push(Action::FinishDeclaration);
                }
                for id in self.potential_attackers(*player) {
                    if combat.attackers.iter().any(|a| a.id == id) {
                        continue;
                    }
                    for t in &targets {
                        out.push(Action::Attack {
                            attacker: id,
                            target: *t,
                        });
                    }
                }
            }
            Pending::DeclareBlockers { player } => {
                out.push(Action::FinishDeclaration);
                let combat = self.combat.as_ref().unwrap();
                for b in self.battlefield_of(*player).collect::<Vec<_>>() {
                    if !self.is_creature(b) || self.obj(b).tapped || combat.blocks.contains_key(&b)
                    {
                        continue;
                    }
                    for a in &combat.attackers {
                        if self.attack_defender(a.target) != Some(*player) {
                            continue;
                        }
                        if self.can_block(b, a.id) {
                            out.push(Action::Block {
                                blocker: b,
                                attacker: a.id,
                            });
                        }
                    }
                }
            }
            Pending::AssignDamage { options, .. } => {
                for i in 0..options.len() {
                    out.push(Action::ChooseOption(i as u32));
                }
            }
            Pending::CommanderToCommandZone { .. } => {
                out.push(Action::ChooseOption(1));
                out.push(Action::ChooseOption(0));
            }
            Pending::LegendRule { candidates, .. } => {
                for i in 0..candidates.len() {
                    out.push(Action::ChooseOption(i as u32));
                }
            }
            Pending::Discard { player, .. } => {
                for &c in self.hand(*player) {
                    out.push(Action::Discard(c));
                }
            }
            Pending::Choose {
                options,
                picked,
                min,
                max,
                ..
            } => {
                if picked.len() as u32 >= *min {
                    out.push(Action::FinishDeclaration);
                }
                if (picked.len() as u32) < *max {
                    for &o in options {
                        if !picked.contains(&o) {
                            out.push(Action::Pick(o));
                        }
                    }
                }
            }
            Pending::ChooseTargets { options, .. } => {
                for i in 0..options.len() {
                    out.push(Action::ChooseOption(i as u32));
                }
            }
            Pending::YesNo { .. } => {
                out.push(Action::ChooseOption(1));
                out.push(Action::ChooseOption(0));
            }
            Pending::CastFree {
                options, optional, ..
            } => {
                for i in 0..options.len() {
                    out.push(Action::ChooseOption(i as u32));
                }
                if *optional {
                    out.push(Action::ChooseOption(options.len() as u32));
                }
            }
        }
        out
    }

    /// Offer the controller of the resolution casts from among `cards` (see
    /// `Effect::CastFromEffect`); sets `Pending::CastFree` when there is a castable option.
    pub(crate) fn offer_effect_cast(
        &mut self,
        r: &mut crate::state::Resolution,
        cards: Vec<ObjectId>,
        remaining: u32,
        optional: bool,
        exile_after: bool,
        free: bool,
    ) {
        if remaining == 0 {
            return;
        }
        let p = r.controller;
        let mut options = vec![];
        for &card in &cards {
            let Some(o) = self.try_obj(card) else {
                continue;
            };
            if matches!(o.zone, Zone::Battlefield | Zone::Stack) {
                continue;
            }
            let d = self.def_of(card);
            for face in d.playable_faces() {
                let f = &d.faces[face as usize];
                if f.type_line.has(CardType::Land) {
                    continue;
                }
                if !free {
                    if !f.mana_cost.exists {
                        continue;
                    }
                    let cost = self.spell_cost_alt(p, card, face, 0, 0);
                    if self
                        .with_convoke(f.convoke, || self.find_payment(p, &cost))
                        .is_none()
                    {
                        continue;
                    }
                }
                let mut mode_targets: Vec<(u8, Vec<Vec<Target>>)> = vec![];
                if f.type_line.has_sub("Aura") {
                    if f.enchant.is_none() {
                        continue;
                    }
                    mode_targets.push((
                        0,
                        self.aura_targets(p, card, face)
                            .into_iter()
                            .map(|t| vec![t])
                            .collect(),
                    ));
                } else if let Some(sp) = f.spell.as_ref() {
                    if sp.modes.is_empty() {
                        mode_targets.push((
                            0,
                            if sp.targets.is_empty() {
                                vec![vec![]]
                            } else {
                                self.target_combos(p, &sp.targets, Some(card))
                            },
                        ));
                    } else {
                        for (mi, (specs, _)) in sp.modes.iter().enumerate() {
                            mode_targets.push((
                                mi as u8,
                                if specs.is_empty() {
                                    vec![vec![]]
                                } else {
                                    self.target_combos(p, specs, Some(card))
                                },
                            ));
                        }
                    }
                } else {
                    mode_targets.push((0, vec![vec![]]));
                }
                for (mode, sets) in mode_targets {
                    for t in sets {
                        options.push(crate::state::FreeCastOption {
                            card,
                            face,
                            mode,
                            targets: t,
                        });
                    }
                }
            }
        }
        if options.is_empty() {
            return;
        }
        r.awaiting = Some(crate::state::Awaiting::CastFree {
            cards,
            remaining,
            optional,
            exile_after,
            free,
        });
        self.pending = Pending::CastFree {
            player: p,
            options,
            optional,
        };
    }

    /// Answer a `Pending::CastFree`: cast the chosen option (None = decline), then offer more.
    pub(crate) fn answer_effect_cast(&mut self, choice: Option<crate::state::FreeCastOption>) {
        let Some(mut r) = self.resolving.take() else {
            return;
        };
        if let Some(crate::state::Awaiting::CastFree {
            mut cards,
            remaining,
            optional,
            exile_after,
            free,
        }) = r.awaiting.take()
        {
            if let Some(opt) = choice {
                let p = r.controller;
                cards.retain(|&c| c != opt.card);
                self.cast_from_effect(p, opt, exile_after, free);
                self.offer_effect_cast(&mut r, cards, remaining - 1, optional, exile_after, free);
            }
        }
        self.resolving = Some(r);
    }

    /// Cast a spell from an effect (no timing restrictions; mana cost paid unless `free`).
    fn cast_from_effect(
        &mut self,
        p: PlayerId,
        opt: crate::state::FreeCastOption,
        exile_after: bool,
        free: bool,
    ) {
        let card = opt.card;
        let face = opt.face;
        let from = self.obj(card).zone;
        let f = self.def_of(card).faces[face as usize].clone();
        let cost = if free {
            ManaCost::default()
        } else {
            self.spell_cost_alt(p, card, face, 0, 0)
        };
        if !free {
            match self.with_convoke(f.convoke, || self.find_payment(p, &cost)) {
                Some(pay) => {
                    self.convoke_ctx.set(f.convoke);
                    self.pay(p, &pay);
                    self.convoke_ctx.set(false);
                }
                None => return,
            }
        }
        let new = self.move_to(card, Zone::Stack, false);
        {
            let o = self.obj_mut(new);
            o.face = face;
            o.x = 0;
            o.targets = opt.targets;
            o.controller = p;
            o.cast_from = Some(from);
            o.mode = opt.mode;
            o.alt = 0;
            o.effect_cast = if exile_after { 2 } else { 1 };
        }
        self.player_mut(p).spells_cast_this_turn += 1;
        self.emit(EventKind::SpellCast {
            player: p,
            card: new,
            name: f.name.clone(),
            cost: cost.to_string(),
            mana_value: f.mana_cost.mana_value(),
            from,
            x: 0,
        });
        self.on_cast(p, new);
        if self.zones.stack.len() as u32 > self.config.caps.stack_depth {
            self.cap_hit("stack_depth", self.config.caps.stack_depth as u64);
        }
    }

    /// Apply an action for the pending decision, then run the game until the next decision.
    pub fn apply(&mut self, action: Action) -> Result<(), ActionError> {
        if self.is_over() {
            return Err(ActionError::GameOver);
        }
        let Some(p) = self.pending.player() else {
            return Err(ActionError::GameOver);
        };
        if action == Action::Concede {
            self.action_log.push((p, action));
            self.lose(p, "conceded");
            self.pending = Pending::None;
            self.check_game_over();
            self.advance();
            return Ok(());
        }
        if !self.legal_actions().contains(&action) {
            return Err(ActionError::Illegal(action));
        }
        self.apply_unchecked(p, action);
        Ok(())
    }

    /// Apply an action already known to be legal (e.g. taken from `legal_actions`).
    pub fn apply_unchecked(&mut self, p: PlayerId, action: Action) {
        self.total_actions += 1;
        self.turn.actions_this_turn += 1;
        if self.config.record_events && !matches!(action, Action::PassPriority) {
            self.emit(EventKind::Decision {
                player: p,
                action: format!("{:?}", action),
            });
        }
        self.action_log.push((p, action.clone()));
        let pending = std::mem::replace(&mut self.pending, Pending::None);
        match (pending, action) {
            (Pending::Mulligan { .. }, Action::Keep) => self.do_keep(p),
            (Pending::Mulligan { .. }, Action::Mulligan) => self.do_mulligan(p),
            (Pending::Bottom { remaining, .. }, Action::Bottom(c)) => {
                let name = self.name(c);
                let lib = Zone::Library(p);
                self.move_to(c, lib, false);
                self.emit(EventKind::PutOnBottom {
                    player: p,
                    card: c,
                    name,
                });
                if remaining > 1 {
                    self.pending = Pending::Bottom {
                        player: p,
                        remaining: remaining - 1,
                    };
                } else {
                    self.next_mulligan_decision();
                }
            }
            (Pending::Priority { .. }, Action::PassPriority) => self.pass_priority(p),
            (Pending::Priority { .. }, Action::PlayLand { card, face }) => {
                let name = self.name(card);
                self.player_mut(p).lands_played += 1;
                let new = self.move_to(card, Zone::Battlefield, false);
                self.obj_mut(new).face = face;
                self.enter_battlefield(new, p);
                self.emit(EventKind::LandPlayed {
                    player: p,
                    card: new,
                    name,
                });
                self.on_enter(new);
                self.turn.passes = 0;
            }
            (
                Pending::Priority { .. },
                Action::Cast {
                    card,
                    face,
                    x,
                    targets,
                    mode,
                    alt,
                },
            ) => self.cast(p, card, face, x, targets, mode, alt),
            (
                Pending::Priority { .. },
                Action::Activate {
                    source,
                    ability,
                    targets,
                },
            ) => {
                let a = self.activated_of(source)[ability as usize].clone();
                match a {
                    ActivatedDef::Equip { cost } => {
                        let pay = self
                            .find_payment(p, &cost)
                            .expect("legal action must be payable");
                        self.pay(p, &pay);
                        let name = self.name(source);
                        self.emit(EventKind::AbilityActivated {
                            player: p,
                            source,
                            name,
                            ability: format!("Equip {cost}"),
                        });
                        self.on_targeted(p, false, &targets);
                        self.zones.stack.push(StackItem::Ability(AbilityOnStack {
                            source,
                            controller: p,
                            kind: AbilityKind::Equip,
                            targets,
                            event_player: None,
                            event_object: None,
                            event_amount: None,
                            sacrificed: vec![],
                        }));
                    }
                    ActivatedDef::Ability(ab) => {
                        let plan = self
                            .ability_costs_ok(p, source, &ab)
                            .expect("legal ability must be payable");
                        let taps = plan.taps.clone();
                        let mut sac_lki: Vec<(i32, u32, i32)> = vec![];
                        let station_power = if ab.cost.station {
                            taps.first().map(|&t| self.chars(t).power.max(0))
                        } else {
                            None
                        };
                        let (def, face) = (self.obj(source).def, self.obj(source).face);
                        let mut excl = taps.clone();
                        excl.extend(plan.sacs.iter().copied());
                        if ab.cost.tap || ab.cost.sacrifice_self {
                            excl.push(source);
                        }
                        if let Some(m) = &ab.cost.mana {
                            let pay = self.find_payment_excluding(p, m, &excl).expect("payable");
                            self.pay_excluding(p, &pay, &excl);
                        }
                        if ab.cost.tap {
                            self.tap_permanent(source);
                        }
                        for t in taps {
                            self.tap_permanent(t);
                        }
                        if ab.cost.pay_life > 0 {
                            self.change_life(p, -(ab.cost.pay_life as i32), "paid life");
                        }
                        if ab.cost.pay_energy > 0 {
                            let e = self
                                .player_mut(p)
                                .counters
                                .entry("ENERGY".into())
                                .or_insert(0);
                            *e = e.saturating_sub(ab.cost.pay_energy);
                        }
                        if ab.cost.remove_plus_counters > 0 {
                            *self
                                .obj_mut(source)
                                .counters
                                .entry(CounterKind::PlusOne)
                                .or_insert(0) -= ab.cost.remove_plus_counters as i32;
                        }
                        if ab.cost.per_turn_limit.is_some() {
                            let (h, turn) = (
                                crate::rng::fnv1a64(ab.text.split(" — ").next().unwrap_or("")),
                                self.turn.number,
                            );
                            let o = self.obj_mut(source);
                            o.ability_uses.retain(|u| u.1 == turn);
                            match o.ability_uses.iter_mut().find(|u| u.0 == h) {
                                Some(u) => u.2 += 1,
                                None => o.ability_uses.push((h, turn, 1)),
                            }
                        }
                        if let Some(l) = ab.cost.loyalty {
                            let turn = self.turn.number;
                            let o = self.obj_mut(source);
                            *o.counters.entry(CounterKind::Loyalty).or_insert(0) += l;
                            o.loyalty_turn = turn;
                        }
                        for &sac in &plan.sacs {
                            sac_lki.push((
                                self.chars(sac).power,
                                self.face_of(sac).mana_cost.mana_value(),
                                self.chars(sac).toughness,
                            ));
                        }
                        for sac in plan.sacs {
                            let owner = self.obj(sac).owner;
                            self.move_to(sac, Zone::Graveyard(owner), false);
                        }
                        for dc in plan.discards {
                            let name = self.name(dc);
                            self.discard_move(dc, p);
                            self.emit(EventKind::Discard {
                                player: p,
                                card: dc,
                                name,
                            });
                        }
                        let name = self.name(source);
                        self.emit(EventKind::AbilityActivated {
                            player: p,
                            source,
                            name,
                            ability: ab.text.clone(),
                        });
                        if ab.cost.untap_self {
                            self.obj_mut(source).tapped = false;
                        }
                        if let Some((kind, n)) = &ab.cost.remove_counters {
                            *self
                                .obj_mut(source)
                                .counters
                                .entry(CounterKind::named(kind))
                                .or_insert(0) -= *n as i32;
                        }
                        if let Some((n, sel)) = &ab.cost.exile_from_graveyard {
                            // Exile the least valuable matching cards (lowest mana value first).
                            let mut cands: Vec<ObjectId> = self.zones.graveyard[p as usize]
                                .iter()
                                .copied()
                                .filter(|&c| c != source && self.matches(sel, p, Some(source), c))
                                .collect();
                            cands.sort_by_key(|&c| (self.face_of(c).mana_cost.mana_value(), c));
                            for c in cands.into_iter().take(*n as usize) {
                                self.move_to(c, Zone::Exile, false);
                            }
                        }
                        if ab.cost.sacrifice_self {
                            let owner = self.obj(source).owner;
                            self.move_to(source, Zone::Graveyard(owner), false);
                        } else if ab.cost.exile_self {
                            self.move_to(source, Zone::Exile, false);
                        }
                        if ab.cost.discard_self {
                            let name = self.name(source);
                            let new = self.discard_move(source, p);
                            self.emit(EventKind::Discard {
                                player: p,
                                card: source,
                                name,
                            });
                            if ab.text.starts_with("Cycling") {
                                self.on_cycled(new);
                            }
                        }
                        if self.kx_special_action(source, &ab) {
                            self.turn.passes = 0;
                            self.check_caps();
                            self.advance();
                            return;
                        }
                        self.on_targeted(p, false, &targets);
                        self.zones.stack.push(StackItem::Ability(AbilityOnStack {
                            source,
                            controller: p,
                            kind: AbilityKind::Activated {
                                def,
                                face,
                                index: ability as u16,
                                granted: (ability as usize
                                    >= self.defs[def as usize].faces[face as usize]
                                        .activated
                                        .len())
                                .then(|| Box::new(ab.clone())),
                            },
                            targets,
                            event_player: None,
                            event_object: None,
                            event_amount: station_power,
                            sacrificed: sac_lki,
                        }));
                    }
                }
                self.turn.passes = 0;
            }
            (Pending::DeclareAttackers { .. }, Action::Attack { attacker, target }) => {
                self.player_mut(p).attackers_this_turn += 1;
                let tax = self.attack_tax(target);
                if tax > 0 {
                    if let Some(pay) = self.find_payment(p, &ManaCost::generic(tax)) {
                        self.pay(p, &pay);
                    }
                }
                if !self.has_kw(attacker, Keyword::Vigilance) {
                    self.tap_permanent(attacker);
                }
                let name = self.name(attacker);
                let tname = match target {
                    AttackTarget::Player(q) => self.player(q).name.clone(),
                    AttackTarget::Planeswalker(o) => self.name(o),
                };
                self.combat.as_mut().unwrap().attackers.push(AttackerInfo {
                    id: attacker,
                    target,
                    blocked: false,
                    blockers: vec![],
                });
                self.emit(EventKind::Attack {
                    attacker,
                    name,
                    target: tname,
                });
                self.on_attack(attacker);
                self.pending = Pending::DeclareAttackers { player: p };
            }
            (Pending::DeclareAttackers { .. }, Action::FinishDeclaration) => {
                if self
                    .combat
                    .as_ref()
                    .map(|c| !c.attackers.is_empty())
                    .unwrap_or(false)
                {
                    self.scan_triggers_pub(|st, src, ev| {
                        matches!(ev, crate::script::TriggerEvent::YouAttack)
                            && st.obj(src).controller == p
                    });
                    let attackers: Vec<ObjectId> = self
                        .combat
                        .as_ref()
                        .map(|c| c.attackers.iter().map(|a| a.id).collect())
                        .unwrap_or_default();
                    self.scan_triggers_pub(|st, src, ev| match ev {
                        crate::script::TriggerEvent::AttackWith { filter, who } => {
                            let me = st.obj(src).controller;
                            let who_ok = match who {
                                None | Some(crate::script::Who::Any) => true,
                                Some(crate::script::Who::You) => p == me,
                                Some(crate::script::Who::Opponents) => p != me,
                            };
                            who_ok
                                && attackers
                                    .iter()
                                    .any(|&a| st.matches(filter, me, Some(src), a))
                        }
                        _ => false,
                    });
                    if attackers.len() == 1 {
                        let a = attackers[0];
                        let prev = self.event_object_ctx.replace(a);
                        self.scan_triggers_pub(|st, src, ev| match ev {
                            crate::script::TriggerEvent::AttacksAlone(sel) => {
                                st.matches(sel, st.obj(src).controller, Some(src), a)
                            }
                            _ => false,
                        });
                        self.event_object_ctx = prev;
                    }
                }
                // Exalted: a creature attacking alone gets +1/+1 for each exalted instance.
                let alone = self
                    .combat
                    .as_ref()
                    .filter(|c| c.attackers.len() == 1)
                    .map(|c| c.attackers[0].id);
                if let Some(a) = alone {
                    let n = self
                        .battlefield_of(p)
                        .filter(|&id| self.has_kw(id, Keyword::Exalted))
                        .count() as i32;
                    if n > 0 {
                        self.eot_pumps.push(EotPump {
                            object: a,
                            power: n,
                            toughness: n,
                            keywords: Default::default(),
                        });
                    }
                }
                self.flow = Flow::Priority;
            }
            (Pending::DeclareBlockers { .. }, Action::Block { blocker, attacker }) => {
                let c = self.combat.as_mut().unwrap();
                c.blocks.insert(blocker, attacker);
                let mut first_block = false;
                if let Some(a) = c.attackers.iter_mut().find(|a| a.id == attacker) {
                    first_block = !a.blocked;
                    a.blocked = true;
                    a.blockers.push(blocker);
                }
                if first_block {
                    self.on_blocked(attacker);
                }
                self.on_blocks(blocker);
                self.on_block_pair(attacker, blocker);
                let name = self.name(blocker);
                self.emit(EventKind::Block {
                    blocker,
                    attacker,
                    name,
                });
                self.pending = Pending::DeclareBlockers { player: p };
            }
            (Pending::DeclareBlockers { .. }, Action::FinishDeclaration) => {
                self.finish_blockers(p);
            }
            (
                Pending::AssignDamage {
                    attacker, options, ..
                },
                Action::ChooseOption(i),
            ) => {
                self.combat
                    .as_mut()
                    .unwrap()
                    .assignments
                    .insert(attacker, options[i as usize].clone());
                self.continue_damage();
            }
            (Pending::CommanderToCommandZone { object, .. }, Action::ChooseOption(i)) => {
                if i == 1 {
                    self.move_to(object, Zone::Command, false);
                } else {
                    self.declined_commander_moves.push(object);
                }
            }
            (Pending::LegendRule { candidates, .. }, Action::ChooseOption(i)) => {
                for (j, &c) in candidates.iter().enumerate() {
                    if j as u32 != i {
                        let owner = self.obj(c).owner;
                        self.emit(EventKind::Sba {
                            action: "legend rule".into(),
                            object: Some(c),
                        });
                        self.move_to(c, Zone::Graveyard(owner), false);
                    }
                }
            }
            (Pending::Discard { remaining, .. }, Action::Discard(c)) => {
                let name = self.name(c);
                self.discard_move(c, p);
                self.emit(EventKind::Discard {
                    player: p,
                    card: c,
                    name,
                });
                if remaining > 1 {
                    self.pending = Pending::Discard {
                        player: p,
                        remaining: remaining - 1,
                    };
                }
            }
            (
                Pending::Choose {
                    player,
                    purpose,
                    options,
                    min,
                    max,
                    mut picked,
                },
                Action::Pick(o),
            ) => {
                picked.push(o);
                if picked.len() as u32 >= max {
                    self.finish_choice(picked);
                } else {
                    self.pending = Pending::Choose {
                        player,
                        purpose,
                        options,
                        min,
                        max,
                        picked,
                    };
                }
            }
            (Pending::Choose { picked, .. }, Action::FinishDeclaration) => {
                self.finish_choice(picked)
            }
            (
                Pending::ChooseTargets {
                    trigger,
                    options,
                    modes,
                    ..
                },
                Action::ChooseOption(i),
            ) => {
                let mode = modes.get(i as usize).copied().unwrap_or(0);
                self.push_trigger_mode(trigger, options[i as usize].clone(), mode);
            }
            (Pending::YesNo { .. }, Action::ChooseOption(i)) => self.answer_may(i == 1),
            (Pending::CastFree { options, .. }, Action::ChooseOption(i)) => {
                self.answer_effect_cast(options.get(i as usize).cloned())
            }
            (pending, action) => {
                panic!("apply_unchecked: action {action:?} does not fit pending {pending:?}")
            }
        }
        self.check_caps();
        self.advance();
    }

    #[allow(clippy::too_many_arguments)]
    fn cast(
        &mut self,
        p: PlayerId,
        card: ObjectId,
        face: u8,
        x: u32,
        targets: Vec<Target>,
        mode: u8,
        alt: u8,
    ) {
        let from = self.obj(card).zone;
        let cost = self.spell_cost_alt(p, card, face, x, alt);
        let convoke = self.def_of(card).faces[face as usize].convoke;
        let pay = self
            .with_convoke(convoke, || self.find_payment(p, &cost))
            .expect("legal cast must be payable");
        let name = self.def_of(card).faces[face as usize].name.clone();
        let mv = self.def_of(card).faces[face as usize]
            .mana_cost
            .mana_value()
            + x * self.def_of(card).faces[face as usize].mana_cost.x_count();
        if from == Zone::Command {
            if let Some((owner, idx)) = self.obj(card).commander {
                self.player_mut(owner).commander_casts[idx as usize] += 1;
            }
        }
        let new = self.move_to(card, Zone::Stack, false);
        {
            let o = self.obj_mut(new);
            o.face = face;
            o.x = x;
            o.targets = targets;
            o.controller = p;
            o.cast_from = Some(from);
            o.mode = mode;
            o.alt = alt;
        }
        self.kx_cast(new, face, alt);
        let kicked = alt > 0
            && self.defs[self.obj(new).def as usize].faces[face as usize]
                .alt_costs
                .get((alt - 1) as usize)
                .map(|a| a.label == "kicker")
                .unwrap_or(false);
        self.obj_mut(new).kicked = kicked;
        let times = if kicked {
            self.defs[self.obj(new).def as usize].faces[face as usize].alt_costs[(alt - 1) as usize]
                .times
                .max(1)
        } else {
            0
        };
        self.obj_mut(new).kick_times = times as u8;
        self.convoke_ctx.set(convoke);
        self.pay(p, &pay);
        self.convoke_ctx.set(false);
        {
            let mut bits = 0u8;
            for u in &pay.spent {
                bits |= match u.ty {
                    crate::mana::ManaType::W => 1,
                    crate::mana::ManaType::U => 2,
                    crate::mana::ManaType::B => 4,
                    crate::mana::ManaType::R => 8,
                    crate::mana::ManaType::G => 16,
                    crate::mana::ManaType::C => 0,
                };
            }
            let o = self.obj_mut(new);
            o.mana_spent = pay.spent.len() as u32;
            o.colors_spent = bits;
        }
        if alt > 0 {
            let ac = self.defs[self.obj(new).def as usize].faces[face as usize].alt_costs
                [(alt - 1) as usize]
                .clone();
            self.pay_alt_extras(p, new, &ac);
        }
        let face_down = alt > 0
            && self.defs[self.obj(new).def as usize].faces[face as usize].alt_costs
                [(alt - 1) as usize]
                .label
                == crate::kwext::FACE_DOWN_ALT;
        if let Some(ec) = self.defs[self.obj(new).def as usize].faces[face as usize]
            .extra_cost
            .clone()
            .filter(|_| !face_down)
        {
            self.pay_alt_extras(p, new, &ec);
        }
        self.player_mut(p).spells_cast_this_turn += 1;
        self.emit(EventKind::SpellCast {
            player: p,
            card: new,
            name,
            cost: cost.to_string(),
            mana_value: mv,
            from,
            x,
        });
        self.on_cast(p, new);
        self.turn.passes = 0;
        if self.zones.stack.len() as u32 > self.config.caps.stack_depth {
            self.cap_hit("stack_depth", self.config.caps.stack_depth as u64);
        }
    }

    /// Discard a card: to the graveyard, or into exile with a madness window (CR 702.35).
    pub(crate) fn discard_move(&mut self, c: ObjectId, p: PlayerId) -> ObjectId {
        if self.face_of(c).madness.is_some() && matches!(self.obj(c).zone, Zone::Hand(_)) {
            let n = self.move_to(c, Zone::Exile, false);
            self.obj_mut(n).madness_window = true;
            n
        } else {
            self.move_to(c, Zone::Graveyard(p), false)
        }
    }

    /// Madness cards not cast when their owner passes priority go to the graveyard.
    fn close_madness(&mut self, p: PlayerId) {
        let open: Vec<ObjectId> = self
            .zones
            .exile
            .iter()
            .copied()
            .filter(|&c| self.obj(c).madness_window && self.obj(c).owner == p)
            .collect();
        for c in open {
            self.obj_mut(c).madness_window = false;
            self.move_to(c, Zone::Graveyard(p), false);
        }
    }

    fn pass_priority(&mut self, p: PlayerId) {
        self.close_madness(p);
        self.turn.passes += 1;
        let order = self.apnap_from(self.turn.active);
        if self.turn.passes as usize >= order.len() {
            self.turn.passes = 0;
            if self.zones.stack.is_empty() {
                self.flow = Flow::StepEnd;
            } else {
                self.resolve_top();
                self.turn.priority = self.turn.active;
                self.flow = Flow::Priority;
            }
        } else {
            let i = order.iter().position(|&q| q == p).unwrap_or(0);
            self.turn.priority = order[(i + 1) % order.len()];
            self.flow = Flow::Priority;
        }
    }

    pub(crate) fn resolve_top(&mut self) {
        let Some(item) = self.zones.stack.last().cloned() else {
            return;
        };
        match item {
            StackItem::Spell(id) => {
                let name = self.name(id);
                let o = self.obj(id).clone();
                let f = self.face_of(id).clone();
                if f.is_permanent() {
                    // Aura: target must still be legal.
                    if f.type_line.has_sub("Aura") {
                        let ok = match o.targets.first() {
                            Some(Target::Object(t)) => self
                                .try_obj(*t)
                                .map(|t_o| t_o.zone == Zone::Battlefield)
                                .unwrap_or(false),
                            _ => false,
                        };
                        if !ok {
                            self.emit(EventKind::Fizzle { card: id, name });
                            self.move_to(id, Zone::Graveyard(o.owner), false);
                            return;
                        }
                    }
                    self.emit(EventKind::Resolve { card: id, name });
                    let new = self.move_to(id, Zone::Battlefield, false);
                    self.obj_mut(new).face = o.face;
                    self.obj_mut(new).x = o.x;
                    self.obj_mut(new).kicked = o.kicked;
                    self.obj_mut(new).kick_times = o.kick_times;
                    self.obj_mut(new).mana_spent = o.mana_spent;
                    self.obj_mut(new).colors_spent = o.colors_spent;
                    self.obj_mut(new).was_cast = true;
                    self.obj_mut(new).cast_from = o.cast_from;
                    self.enter_battlefield(new, o.controller);
                    if f.type_line.has_sub("Aura") {
                        if let Some(Target::Object(t)) = o.targets.first() {
                            self.obj_mut(new).attached_to = Some(*t);
                            self.emit(EventKind::Attach {
                                attachment: new,
                                to: *t,
                            });
                        }
                    }
                    self.on_enter(new);
                } else {
                    self.emit(EventKind::Resolve { card: id, name });
                    let spell = if o.alt > 0 {
                        f.alt_costs
                            .get((o.alt - 1) as usize)
                            .and_then(|a| a.spell.as_ref())
                            .or(f.spell.as_ref())
                    } else {
                        f.spell.as_ref()
                    };
                    match spell {
                        Some(sp) => {
                            let (specs, effects) = if sp.modes.is_empty() {
                                (sp.targets.clone(), sp.effects.clone())
                            } else {
                                sp.modes[(o.mode as usize).min(sp.modes.len() - 1)].clone()
                            };
                            self.begin_resolution(
                                id,
                                o.def,
                                o.controller,
                                &specs,
                                o.targets.clone(),
                                o.x,
                                effects,
                                Some(id),
                            );
                            self.continue_resolution();
                        }
                        None => {
                            // Stubbed spell: no effect.
                            let z = self.spell_exit_zone(id);
                            self.move_to(id, z, false);
                        }
                    }
                }
            }
            StackItem::Ability(ab) => {
                self.zones.stack.pop();
                match ab.kind {
                    AbilityKind::Triggered {
                        def,
                        face,
                        index,
                        mode,
                        granted,
                    } => {
                        let mut t = self.trigger_def(def, face, index as usize, &granted);
                        if let Some((mt, me)) = t.modes.get(mode as usize).cloned() {
                            t.targets = mt;
                            t.effects = me;
                        }
                        if let Some(c) = t.condition.as_ref().filter(|c| {
                            !matches!(c, crate::script::Condition::CasterSpellCount { .. })
                        }) {
                            let src = self.try_obj(ab.source).map(|_| ab.source);
                            if !self.condition_holds(c, ab.controller, src) {
                                return; // intervening "if" no longer true: does nothing
                            }
                        }
                        self.begin_resolution(
                            ab.source,
                            def,
                            ab.controller,
                            &t.targets,
                            ab.targets.clone(),
                            0,
                            t.effects,
                            None,
                        );
                        if let Some(r) = self.resolving.as_mut() {
                            r.event_player = ab.event_player;
                            r.event_object = ab.event_object;
                            r.event_amount = ab.event_amount;
                        }
                        self.continue_resolution();
                    }
                    AbilityKind::Activated {
                        def,
                        face,
                        index,
                        granted,
                    } => {
                        let a = match granted {
                            Some(g) => Some(ActivatedDef::Ability(*g)),
                            None => self.defs[def as usize].faces[face as usize]
                                .activated
                                .get(index as usize)
                                .cloned(),
                        };
                        if let Some(ActivatedDef::Ability(a)) = a {
                            self.begin_resolution(
                                ab.source,
                                def,
                                ab.controller,
                                &a.targets,
                                ab.targets.clone(),
                                0,
                                a.effects,
                                None,
                            );
                            if let Some(r) = self.resolving.as_mut() {
                                r.event_amount = ab.event_amount;
                                r.sacrificed = ab.sacrificed.clone();
                            }
                            self.continue_resolution();
                        }
                    }
                    AbilityKind::Delayed { slot } => {
                        if let Some(d) = self.delayed_fired.get(slot as usize).cloned() {
                            self.next_previous = d.remembered.clone();
                            self.begin_resolution(
                                ab.source,
                                d.def,
                                ab.controller,
                                &[],
                                vec![],
                                0,
                                d.effects,
                                None,
                            );
                            self.continue_resolution();
                        }
                    }
                    AbilityKind::Equip => {
                        let ok_src = self
                            .try_obj(ab.source)
                            .map(|s| s.zone == Zone::Battlefield && s.controller == ab.controller)
                            .unwrap_or(false);
                        if let Some(Target::Object(t)) = ab.targets.first() {
                            let ok_t = self
                                .try_obj(*t)
                                .map(|o| {
                                    o.zone == Zone::Battlefield && o.controller == ab.controller
                                })
                                .unwrap_or(false)
                                && self.is_creature(*t);
                            if ok_src && ok_t {
                                let ts = self.new_timestamp();
                                let s = self.obj_mut(ab.source);
                                s.attached_to = Some(*t);
                                s.timestamp = ts;
                                self.bf_version += 1;
                                self.emit(EventKind::Attach {
                                    attachment: ab.source,
                                    to: *t,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    /// Most common creature subtype and color among the nontoken cards `p` owns (all zones).
    pub(crate) fn prominent_type_and_color(
        &self,
        p: PlayerId,
    ) -> (Option<String>, Option<mtg_cards::Color>) {
        let mut types: std::collections::BTreeMap<String, u32> = Default::default();
        let mut colors = [0u32; 5];
        for o in self
            .objects
            .values()
            .filter(|o| o.owner == p && !o.is_token && o.zone != Zone::Removed)
        {
            let f = &self.defs[o.def as usize].faces[0];
            if f.type_line.has(CardType::Creature) {
                for st in &f.type_line.subtypes {
                    *types.entry(st.clone()).or_default() += 1;
                }
            }
            for (i, c) in mtg_cards::Color::ALL.iter().enumerate() {
                if f.colors.contains(*c) {
                    colors[i] += 1;
                }
            }
        }
        let t = types
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map(|x| x.0);
        let (ci, cn) = colors
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(&a.0)))
            .unwrap();
        (
            t,
            if *cn > 0 {
                Some(mtg_cards::Color::ALL[ci])
            } else {
                None
            },
        )
    }

    /// Set up a permanent that just entered the battlefield.
    pub(crate) fn enter_battlefield(&mut self, id: ObjectId, controller: PlayerId) {
        // Clones: enter as a copy of the best matching permanent (highest mana value).
        if let Some(sel) = self.face_of(id).etb_clone.clone() {
            let mods = self.face_of(id).etb_clone_mods.clone();
            let best = self
                .zones
                .battlefield
                .iter()
                .copied()
                .filter(|&o| o != id && self.matches(&sel, controller, Some(id), o))
                .max_by_key(|&o| (self.face_of(o).mana_cost.mana_value(), std::cmp::Reverse(o)));
            if let Some(b) = best {
                let (d, f) = (self.obj(b).def, self.obj(b).face);
                let o = self.obj_mut(id);
                if o.printed_def.is_none() {
                    o.printed_def = Some((o.def, o.face));
                }
                o.def = d;
                o.face = f;
                if let Some(m) = &mods {
                    o.copy_mods = Some(Box::new(m.clone()));
                    if m.nonlegendary {
                        o.nonlegendary = true;
                    }
                }
            }
        }
        // The face may have been set after the zone change: invalidate the static-source cache.
        self.bf_version += 1;
        let f = self.face_of(id).clone();
        let turn = self.turn.number;
        let o = self.obj_mut(id);
        o.controller = controller;
        o.controlled_since = turn;
        o.entered_turn = turn;
        o.tapped = f.enters_tapped;
        if !f.enters_tapped {
            let tapped = self.static_sources().into_iter().any(|s| {
                self.face_of(s).statics.iter().any(|st| match st {
                    crate::behavior::StaticDef::EntersTapped(sel) => {
                        self.matches(sel, self.obj(s).controller, Some(s), id)
                    }
                    _ => false,
                })
            });
            if tapped {
                self.obj_mut(id).tapped = true;
            }
        }
        // Counters it enters with are subject to counter replacements (Doubling Season).
        let loyalty = f
            .loyalty
            .map(|l| self.modified_quantity(id, Some(CounterKind::Loyalty), l));
        let plus = self.modified_quantity(id, Some(CounterKind::PlusOne), f.etb_plus_counters);
        let o = self.obj_mut(id);
        if let Some(l) = loyalty {
            o.counters.insert(CounterKind::Loyalty, l);
        }
        if let Some(d) = f.defense {
            o.counters.insert(CounterKind::Defense, d);
        }
        if plus > 0 {
            *o.counters.entry(CounterKind::PlusOne).or_insert(0) += plus;
        }
        let x = o.x as i32;
        if let Some(what) = &f.etb_choose {
            // Fixed rule: the most common creature type / color among the controller's cards.
            let (t, c) = self.prominent_type_and_color(controller);
            let o = self.obj_mut(id);
            match what.as_str() {
                "type" => o.chosen_type = t,
                _ => o.chosen_color = c,
            }
        }
        for (name, n, plus_x) in &f.etb_counters {
            let n = n + if *plus_x { x } else { 0 };
            if n > 0 {
                let kind = CounterKind::named(name);
                let n = self.modified_quantity(id, Some(kind), n);
                *self.obj_mut(id).counters.entry(kind).or_insert(0) += n;
            }
        }
        self.kx_enter(id, controller);
        self.dn_enter(id);
        if self.face_of(id).kx.start_engines && self.player(controller).speed == 0 {
            self.player_mut(controller).speed = 1;
        }
    }
}
