//! Continuous effects and effective characteristics (rule 613).
//!
//! v1 applies, in layer order: base characteristics (face definition), layer 6 ability-adding
//! static effects, layer 7c power/toughness modifications from static abilities, then counters
//! (also 7c). Within a sublayer, effects apply in timestamp order. Dependency ordering (613.8)
//! is not needed by any effect the engine currently produces; it is listed as a known gap.
use crate::behavior::{Filter, Keyword, StaticDef};
use crate::state::*;
use mtg_cards::CardType;

impl GameState {
    fn filter_matches(&self, f: &Filter, source: ObjectId, target: ObjectId) -> bool {
        let so = self.obj(source);
        let to = self.obj(target);
        if f.other && source == target {
            return false;
        }
        if f.you_control && so.controller != to.controller {
            return false;
        }
        let tf = self.face_of(target);
        if !f.types.iter().all(|t| tf.type_line.has(*t)) {
            return false;
        }
        let changeling = tf.keywords.has(Keyword::Changeling);
        f.subtypes.iter().all(|s| {
            tf.type_line.has_sub(s) || (changeling && tf.type_line.has(CardType::Creature))
        }) && f
            .sel
            .as_ref()
            .map(|s| self.matches_base(s, so.controller, Some(source), target))
            .unwrap_or(true)
    }

    fn apply_static(
        &self,
        st: &StaticDef,
        s: ObjectId,
        id: ObjectId,
        c: &mut Chars,
        pt_mods: &mut Vec<(i32, i32)>,
    ) {
        match st {
            StaticDef::Attached {
                power,
                toughness,
                keywords,
            } => {
                if self.obj(s).attached_to == Some(id) {
                    c.keywords = c.keywords.union(*keywords);
                    pt_mods.push((*power, *toughness));
                }
            }
            StaticDef::Anthem {
                filter,
                power,
                toughness,
                keywords,
            } => {
                if self.filter_matches(filter, s, id) {
                    c.keywords = c.keywords.union(*keywords);
                    pt_mods.push((*power, *toughness));
                }
            }
            StaticDef::Conditional { condition, inner } => {
                if self.condition_holds(condition, self.obj(s).controller, Some(s)) {
                    self.apply_static(inner, s, id, c, pt_mods);
                }
            }
            StaticDef::Buff {
                scope,
                power,
                toughness,
                negate,
                keywords,
            } => {
                let applies = match scope {
                    crate::behavior::BuffScope::SelfOnly => s == id,
                    crate::behavior::BuffScope::Attached => self.obj(s).attached_to == Some(id),
                    crate::behavior::BuffScope::Matching(sel) => {
                        self.matches_base(sel, self.obj(s).controller, Some(s), id)
                    }
                };
                if applies {
                    c.keywords = c.keywords.union(*keywords);
                    let mut p = self.static_amount(power, s);
                    let mut t = self.static_amount(toughness, s);
                    if negate.0 {
                        p = -p;
                    }
                    if negate.1 {
                        t = -t;
                    }
                    if p != 0 || t != 0 {
                        pt_mods.push((p, t));
                    }
                }
            }
            StaticDef::GrantMana { .. }
            | StaticDef::NoMaxHandSize
            | StaticDef::Becomes { .. }
            | StaticDef::MustAttack(_)
            | StaticDef::GrantAbility { .. }
            | StaticDef::NoUntap(_)
            | StaticDef::EffectTrigger(_)
            | StaticDef::ManaBoost { .. }
            | StaticDef::AttackTax { .. }
            | StaticDef::EntersTapped(_)
            | StaticDef::CantCast { .. }
            | StaticDef::ExtraTrigger { .. }
            | StaticDef::FlashFor(_)
            | StaticDef::ExtraLandPlays { .. }
            | StaticDef::MayPlayFrom { .. }
            | StaticDef::CantBlockBy { .. }
            | StaticDef::DamageMod { .. }
            | StaticDef::QuantityMod { .. }
            | StaticDef::GrantTrigger { .. }
            | StaticDef::Restrict { .. }
            | StaticDef::Kw(_) => {}
            StaticDef::AddTypes {
                scope,
                types,
                subtypes,
                all_basic_land_types,
            } => {
                if self.in_scope(scope, s, id) {
                    for t in types {
                        if !c.types.types.contains(t) {
                            c.types.types.push(*t);
                        }
                    }
                    let mut subs: Vec<String> = subtypes.clone();
                    if *all_basic_land_types {
                        subs.extend(
                            ["Plains", "Island", "Swamp", "Mountain", "Forest"]
                                .iter()
                                .map(|x| x.to_string()),
                        );
                    }
                    for st in subs {
                        if !c.types.subtypes.contains(&st) {
                            c.types.subtypes.push(st);
                        }
                    }
                }
            }
        }
    }

    /// Apply a static ability of a temporary effect (Buff only; restrictions are read in combat).
    fn apply_temp_static(
        &self,
        st: &StaticDef,
        te: &TempEffect,
        id: ObjectId,
        c: &mut Chars,
        pt_mods: &mut Vec<(i32, i32)>,
    ) {
        if let StaticDef::Buff {
            scope: crate::behavior::BuffScope::Matching(sel),
            power,
            toughness,
            negate,
            keywords,
        } = st
        {
            let src = self.try_obj(te.source).map(|_| te.source);
            if self.matches_base(sel, te.controller, src, id) {
                c.keywords = c.keywords.union(*keywords);
                let amt = |a: &crate::script::Amount| match a {
                    crate::script::Amount::N(n) => *n,
                    crate::script::Amount::Count(s2) => self.count_matching(s2, te.controller, src),
                    a if reads_pt(a) => 0,
                    a => self.eval_amount(a, te.controller, src),
                };
                let k = te.count as i32;
                let (mut p, mut t) = (amt(power) * k, amt(toughness) * k);
                if negate.0 {
                    p = -p;
                }
                if negate.1 {
                    t = -t;
                }
                if p != 0 || t != 0 {
                    pt_mods.push((p, t));
                }
            }
        }
    }

    pub(crate) fn in_scope_pub(
        &self,
        scope: &crate::behavior::BuffScope,
        src: ObjectId,
        id: ObjectId,
    ) -> bool {
        self.in_scope(scope, src, id)
    }

    fn in_scope(&self, scope: &crate::behavior::BuffScope, src: ObjectId, id: ObjectId) -> bool {
        match scope {
            crate::behavior::BuffScope::SelfOnly => src == id,
            crate::behavior::BuffScope::Attached => self.obj(src).attached_to == Some(id),
            crate::behavior::BuffScope::Matching(sel) => {
                self.matches_base(sel, self.obj(src).controller, Some(src), id)
            }
        }
    }

    /// The source's statics, with conditional ones unwrapped while their condition holds.
    fn active_statics(&self, s: ObjectId) -> Vec<&StaticDef> {
        let c = self.obj(s).controller;
        self.face_of(s)
            .statics
            .iter()
            .filter_map(|st| match st {
                StaticDef::Conditional { condition, inner } => self
                    .condition_holds(condition, c, Some(s))
                    .then_some(inner.as_ref()),
                st => Some(st),
            })
            .collect()
    }

    /// Permanents with combat-restriction statics (cached per battlefield version).
    fn restriction_sources(&self) -> Vec<ObjectId> {
        if let Some((v, list)) = self.restrict_cache.borrow().as_ref() {
            if *v == self.bf_version {
                return list.clone();
            }
        }
        let list: Vec<ObjectId> = self
            .static_sources()
            .into_iter()
            .filter(|&s| {
                self.face_of(s).statics.iter().any(|st| {
                    let st = match st {
                        StaticDef::Conditional { inner, .. } => inner.as_ref(),
                        st => st,
                    };
                    matches!(
                        st,
                        StaticDef::Restrict { .. } | StaticDef::CantBlockBy { .. }
                    )
                })
            })
            .collect();
        *self.restrict_cache.borrow_mut() = Some((self.bf_version, list.clone()));
        list
    }

    /// Combat restrictions from static abilities: (can't attack, can't block) for a creature.
    pub fn restricted(&self, id: ObjectId) -> (bool, bool) {
        let (mut a, mut b) = (false, false);
        for (ti, te) in self.temp_effects.iter().enumerate() {
            self.temp_remembered.set(ti);
            for st in &te.statics {
                if let StaticDef::Restrict {
                    scope: crate::behavior::BuffScope::Matching(sel),
                    cant_attack,
                    cant_block,
                } = st
                {
                    let src = self.try_obj(te.source).map(|_| te.source);
                    if self.matches_base(sel, te.controller, src, id) {
                        a |= *cant_attack;
                        b |= *cant_block;
                    }
                }
            }
            self.temp_remembered.set(usize::MAX);
        }
        for s in self.restriction_sources() {
            for st in self.active_statics(s) {
                if let StaticDef::Restrict {
                    scope,
                    cant_attack,
                    cant_block,
                } = st
                {
                    if self.in_scope(scope, s, id) {
                        a |= *cant_attack;
                        b |= *cant_block;
                    }
                }
            }
        }
        (a, b)
    }

    /// "Can't be blocked by ..." restrictions from static abilities.
    pub fn block_forbidden(&self, blocker: ObjectId, attacker: ObjectId) -> bool {
        for (ti, te) in self.temp_effects.iter().enumerate() {
            self.temp_remembered.set(ti);
            let src = self.try_obj(te.source).map(|_| te.source);
            let hit = te.statics.iter().any(|st| {
                matches!(st, StaticDef::CantBlockBy { attacker: asel, blocker: bsel }
                    if self.matches_base(asel, te.controller, src, attacker)
                        && bsel.as_ref().map(|b| self.matches_base(b, te.controller, src, blocker)).unwrap_or(true))
            });
            self.temp_remembered.set(usize::MAX);
            if hit {
                return true;
            }
        }
        for s in self.restriction_sources() {
            for st in self.active_statics(s) {
                if let StaticDef::CantBlockBy {
                    attacker: asel,
                    blocker: bsel,
                } = st
                {
                    let c = self.obj(s).controller;
                    if self.matches(asel, c, Some(s), attacker)
                        && bsel
                            .as_ref()
                            .map(|b| self.matches(b, c, Some(s), blocker))
                            .unwrap_or(true)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Number of tokens (`kind` None) or counters of `kind` actually created/put on `obj` after
    /// replacement effects: additions apply before multipliers (the order that gives the most).
    pub fn modified_quantity(&self, obj: ObjectId, kind: Option<CounterKind>, n: i32) -> i32 {
        if n <= 0 {
            return n;
        }
        let (mut plus, mut mult) = (0i32, 1i32);
        for s in self.static_sources() {
            let ctrl = self.obj(s).controller;
            for st in &self.face_of(s).statics {
                let StaticDef::QuantityMod {
                    tokens,
                    filter,
                    counter,
                    kind: k,
                } = st
                else {
                    continue;
                };
                if *tokens != kind.is_none() {
                    continue;
                }
                if let (Some(c), Some(kd)) = (counter, kind) {
                    if CounterKind::named(c) != kd {
                        continue;
                    }
                }
                if !self.matches_base(filter, ctrl, Some(s), obj) {
                    continue;
                }
                match k.as_str() {
                    "double" => mult = (mult * 2).min(1 << 12),
                    "triple" => mult = (mult * 3).min(1 << 12),
                    p => {
                        plus += p
                            .strip_prefix("plus:")
                            .and_then(|x| x.parse().ok())
                            .unwrap_or(0)
                    }
                }
            }
        }
        ((n + plus) * mult).min(1000)
    }

    /// Damage after replacement effects (prevention, "plus N", doubling) from static abilities
    /// of permanents and from temporary effects.
    pub fn modified_damage(&self, src: ObjectId, t: DamageTarget, n: i32, combat: bool) -> i32 {
        let mut mods: Vec<(PlayerId, Option<ObjectId>, Option<usize>, &StaticDef)> = vec![];
        for s in self.static_sources() {
            for st in &self.face_of(s).statics {
                if matches!(st, StaticDef::DamageMod { .. }) {
                    mods.push((self.obj(s).controller, Some(s), None, st));
                }
            }
        }
        for (ti, te) in self.temp_effects.iter().enumerate() {
            for st in &te.statics {
                if matches!(st, StaticDef::DamageMod { .. }) {
                    mods.push((
                        te.controller,
                        self.try_obj(te.source).map(|_| te.source),
                        Some(ti),
                        st,
                    ));
                }
            }
        }
        if mods.is_empty() {
            return n;
        }
        let (mut plus, mut double, mut prevent, mut minus) = (0, 0u32, false, 0i32);
        for (ctrl, msrc, ti, st) in mods {
            let StaticDef::DamageMod {
                source,
                to_players,
                to_objects,
                combat: c,
                kind,
            } = st
            else {
                continue;
            };
            if c.map(|c| c != combat).unwrap_or(false) {
                continue;
            }
            self.temp_remembered.set(ti.unwrap_or(usize::MAX));
            let src_ok = source
                .as_ref()
                .map(|sel| self.try_obj(src).is_some() && self.matches_base(sel, ctrl, msrc, src))
                .unwrap_or(true);
            let tgt_ok = match t {
                DamageTarget::Player(p) => match to_players {
                    None => false,
                    Some(None) | Some(Some(crate::script::Who::Any)) => true,
                    Some(Some(crate::script::Who::You)) => p == ctrl,
                    Some(Some(crate::script::Who::Opponents)) => p != ctrl,
                },
                DamageTarget::Object(o) => to_objects
                    .as_ref()
                    .map(|sel| self.try_obj(o).is_some() && self.matches_base(sel, ctrl, msrc, o))
                    .unwrap_or(false),
            };
            self.temp_remembered.set(usize::MAX);
            if !(src_ok && tgt_ok) {
                continue;
            }
            match kind.as_str() {
                "prevent" => prevent = true,
                "double" => double += 1,
                k => {
                    if let Some(x) = k.strip_prefix("plus:").and_then(|x| x.parse::<i32>().ok()) {
                        plus += x;
                    }
                    if let Some(x) = k.strip_prefix("minus:").and_then(|x| x.parse::<i32>().ok()) {
                        minus += x;
                    }
                }
            }
        }
        if prevent {
            return 0;
        }
        // The affected player's controller orders replacements; additions first, then doubling.
        // Partial prevention ("prevent 1 of that damage") applies first, as the affected player
        // would choose.
        let mut m = (n - minus).max(0) + plus;
        if n - minus <= 0 {
            return 0;
        }
        for _ in 0..double.min(10) {
            m *= 2;
        }
        m
    }

    /// Amount of a static ability (counts use printed characteristics to avoid layer recursion).
    fn static_amount(&self, a: &crate::script::Amount, src: ObjectId) -> i32 {
        use crate::script::Amount;
        match a {
            Amount::N(n) => *n,
            Amount::Count(sel) => self.count_matching(sel, self.obj(src).controller, Some(src)),
            Amount::CountersOnSelf(k) => *self
                .obj(src)
                .counters
                .get(&CounterKind::named(k))
                .unwrap_or(&0),
            // Amounts that read characteristics would recurse into this computation.
            a if reads_pt(a) => 0,
            // Everything else ("your life total", hand size, graveyard counts, ...): the
            // general evaluator. (Previously these all counted as 0, so e.g. Death's Shadow
            // never shrank.)
            a => self.eval_amount(a, self.obj(src).controller, Some(src)),
        }
    }

    /// Evaluate a condition from `me`'s point of view (printed types; no layer recursion).
    pub fn condition_holds(
        &self,
        cond: &crate::script::Condition,
        me: PlayerId,
        src: Option<ObjectId>,
    ) -> bool {
        match cond {
            crate::script::Condition::Present { filter, min, max } => {
                let n = self.count_matching(filter, me, src) as u32;
                n >= *min && max.map(|m| n <= m).unwrap_or(true)
            }
            crate::script::Condition::YourTurn => self.turn.active == me,
            crate::script::Condition::NotYourTurn => self.turn.active != me,
            crate::script::Condition::All(cs) => {
                cs.iter().all(|c| self.condition_holds(c, me, src))
            }
            crate::script::Condition::DefinedMatches { .. } => false,
            crate::script::Condition::CasterSpellCount { min, max } => {
                let n = self.player(me).spells_cast_this_turn;
                n >= *min && max.map(|m| n <= m).unwrap_or(true)
            }
            crate::script::Condition::XAtLeast(n) => self.x_ctx.get() >= *n,
            crate::script::Condition::SpellsLastTurn { min, max, total } => {
                let n = if *total {
                    self.spells_last_turn_total
                } else {
                    self.spells_last_turn_max
                };
                n >= *min && max.map(|m| n <= m).unwrap_or(true)
            }
            crate::script::Condition::IsDay(d) => self.day == Some(*d),
            crate::script::Condition::MaxSpeed => self.player(me).speed >= 4,
            crate::script::Condition::WasCast => src
                .and_then(|s| self.try_obj(s))
                .map(|o| o.was_cast)
                .unwrap_or(false),
            crate::script::Condition::Kicked => src
                .and_then(|s| self.try_obj(s))
                .map(|o| o.kicked)
                .unwrap_or(false),
            crate::script::Condition::AmountIn { amount, min, max } => {
                let n = self.eval_amount(amount, me, src).max(0) as u32;
                n >= *min && max.map(|m| n <= m).unwrap_or(true)
            }
        }
    }

    /// Permanents with static abilities, sorted by timestamp.
    /// Permanents that lose all their abilities ("loses all other abilities"): their own
    /// triggered, activated, static and mana abilities and printed keywords don't apply.
    pub fn stripped(&self) -> Vec<ObjectId> {
        let mut out = vec![];
        for s in self.static_sources_raw() {
            for st in &self.face_of(s).statics {
                if let StaticDef::Becomes {
                    scope,
                    remove_abilities: true,
                    ..
                } = st
                {
                    match scope {
                        crate::behavior::BuffScope::SelfOnly => out.push(s),
                        crate::behavior::BuffScope::Attached => {
                            if let Some(t) = self.obj(s).attached_to {
                                out.push(t);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }

    pub fn is_stripped(&self, id: ObjectId) -> bool {
        self.stripped().contains(&id)
    }

    pub fn static_sources(&self) -> Vec<ObjectId> {
        let raw = self.static_sources_raw();
        let stripped = self.stripped();
        if stripped.is_empty() {
            return raw;
        }
        raw.into_iter().filter(|s| !stripped.contains(s)).collect()
    }

    fn static_sources_raw(&self) -> Vec<ObjectId> {
        if let Some((v, list)) = self.static_cache.borrow().as_ref() {
            if *v == self.bf_version {
                return list.clone();
            }
        }
        let mut srcs: Vec<(u64, ObjectId)> = self
            .zones
            .battlefield
            .iter()
            .filter(|&&s| !self.face_of(s).statics.is_empty())
            .map(|&s| (self.obj(s).timestamp, s))
            .collect();
        srcs.sort();
        let list: Vec<ObjectId> = srcs.into_iter().map(|x| x.1).collect();
        *self.static_cache.borrow_mut() = Some((self.bf_version, list.clone()));
        list
    }

    /// Effective characteristics of an object.
    pub fn chars(&self, id: ObjectId) -> Chars {
        let o = self.obj(id);
        let f = self.face_of(id);
        let mut c = Chars {
            name: f.name.clone(),
            types: f.type_line.clone(),
            colors: f.colors,
            power: f.power.unwrap_or(0),
            toughness: f.toughness.unwrap_or(0),
            keywords: f.keywords,
            controller: o.controller,
        };
        if o.zone != Zone::Battlefield {
            return c;
        }
        if let Some((pw, tg)) = o.base_pt {
            c.power = pw;
            c.toughness = tg;
        }
        // Layer 1: exceptions to a copy effect are part of the copiable values.
        if let Some(m) = &o.copy_mods {
            for t in &m.types {
                if !c.types.types.contains(t) {
                    c.types.types.push(*t);
                }
            }
            for st in &m.subtypes {
                if !c.types.subtypes.contains(st) {
                    c.types.subtypes.push(st.clone());
                }
            }
            for k in &m.keywords {
                c.keywords.insert(*k);
            }
            if let Some((pw, tg)) = m.pt {
                c.power = pw;
                c.toughness = tg;
            }
            if let Some(n) = &m.name {
                c.name = n.clone();
            }
            if m.nonlegendary {
                c.types
                    .supertypes
                    .retain(|s| *s != mtg_cards::typeline::Supertype::Legendary);
            }
        }
        // 7a: characteristic-defining abilities.
        if let Some(sel) = &f.cda_count {
            let n = self.count_matching(sel, o.controller, Some(id));
            c.power = n;
            if !f.cda_power_only {
                c.toughness = n;
            }
        }
        // Layers 4, 5 and 7b: animation effects (types, colors, base power/toughness, abilities).
        for a in self.animations.iter().filter(|a| a.object == id) {
            for t in &a.types {
                if !c.types.types.contains(t) {
                    c.types.types.push(*t);
                }
            }
            if a.replace_subtypes {
                c.types.subtypes.clear();
            }
            for st in &a.subtypes {
                if !c.types.subtypes.contains(st) {
                    c.types.subtypes.push(st.clone());
                }
            }
            if let Some(col) = a.colors {
                c.colors = col;
            }
            if let Some(p) = a.power {
                c.power = p;
            }
            if let Some(t) = a.toughness {
                c.toughness = t;
            }
            c.keywords = c.keywords.union(a.keywords);
        }
        // "Becomes a 3/3 Elk and loses all other abilities" (types, base P/T, colors, keywords).
        let srcs0 = self.static_sources_raw();
        let mut stripped_here = false;
        for &s in &srcs0 {
            for st in &self.face_of(s).statics {
                let StaticDef::Becomes {
                    scope,
                    types,
                    subtypes,
                    remove_card_types,
                    remove_creature_types,
                    remove_land_types,
                    power,
                    toughness,
                    colors,
                    remove_abilities,
                    keywords,
                } = st
                else {
                    continue;
                };
                let in_scope = match scope {
                    crate::behavior::BuffScope::SelfOnly => s == id,
                    crate::behavior::BuffScope::Attached => self.obj(s).attached_to == Some(id),
                    crate::behavior::BuffScope::Matching(_) => false,
                };
                if !in_scope {
                    continue;
                }
                let land_sub = |st: &String| {
                    [
                        "Plains",
                        "Island",
                        "Swamp",
                        "Mountain",
                        "Forest",
                        "Desert",
                        "Gate",
                        "Cave",
                        "Locus",
                        "Lair",
                        "Mine",
                        "Power-Plant",
                        "Tower",
                        "Urza's",
                        "Sphere",
                        "Town",
                    ]
                    .contains(&st.as_str())
                };
                if *remove_card_types {
                    c.types.types.clear();
                }
                if *remove_creature_types {
                    c.types.subtypes.retain(|st| land_sub(st));
                }
                if *remove_land_types {
                    c.types.subtypes.retain(|st| !land_sub(st));
                }
                for t in types {
                    if !c.types.types.contains(t) {
                        c.types.types.push(*t);
                    }
                }
                for st in subtypes {
                    if !c.types.subtypes.contains(st) {
                        c.types.subtypes.push(st.clone());
                    }
                }
                if let Some(col) = colors {
                    c.colors = *col;
                }
                if let Some(p) = power {
                    c.power = *p;
                }
                if let Some(t) = toughness {
                    c.toughness = *t;
                }
                if *remove_abilities {
                    stripped_here = true;
                    c.keywords = crate::behavior::KeywordSet::default();
                }
                c.keywords = c.keywords.union(*keywords);
            }
        }
        if let Some(sel) = f.pump_per.as_ref().filter(|_| !stripped_here) {
            let n = self.count_matching(sel, o.controller, Some(id));
            c.power += n;
            c.toughness += n;
        }
        // Static effects from permanents, ordered by source timestamp (cached per battlefield version).
        let srcs = self.static_sources();
        let mut pt_mods: Vec<(i32, i32)> = vec![];
        for s in srcs {
            for st in &self.face_of(s).statics {
                self.apply_static(st, s, id, &mut c, &mut pt_mods);
            }
        }
        for (ti, te) in self.temp_effects.iter().enumerate() {
            self.temp_remembered.set(ti);
            for st in &te.statics {
                self.apply_temp_static(st, te, id, &mut c, &mut pt_mods);
            }
        }
        self.temp_remembered.set(usize::MAX);
        for e in self.eot_pumps.iter().filter(|e| e.object == id) {
            c.keywords = c.keywords.union(e.keywords);
            pt_mods.push((e.power, e.toughness));
        }
        for (_, ks) in self.eot_debuffs.iter().filter(|e| e.0 == id) {
            c.keywords = crate::behavior::KeywordSet(c.keywords.0 & !ks.0);
        }
        for (p, t) in pt_mods {
            c.power += p;
            c.toughness += t;
        }
        let plus = *o.counters.get(&CounterKind::PlusOne).unwrap_or(&0);
        let minus = *o.counters.get(&CounterKind::MinusOne).unwrap_or(&0);
        c.power += plus - minus;
        c.toughness += plus - minus;
        c
    }

    pub fn is_creature(&self, id: ObjectId) -> bool {
        self.face_of(id).type_line.has(CardType::Creature)
            || (!self.animations.is_empty()
                && self
                    .animations
                    .iter()
                    .any(|a| a.object == id && a.types.contains(&CardType::Creature)))
    }
    pub fn has_kw(&self, id: ObjectId, k: Keyword) -> bool {
        self.chars(id).keywords.has(k)
    }
}

/// Whether an amount depends on a permanent's power or toughness (unsafe inside `chars`).
fn reads_pt(a: &crate::script::Amount) -> bool {
    use crate::script::Amount;
    match a {
        Amount::SourcePower | Amount::SourceToughness => true,
        Amount::Math { amount, .. } | Amount::Compare { amount, .. } => reads_pt(amount),
        Amount::Sum(x, y) | Amount::Product(x, y) => reads_pt(x) || reads_pt(y),
        _ => false,
    }
}
