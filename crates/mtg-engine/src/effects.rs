//! Executing DSL effects: targets, resolution (resumable across player choices), triggers,
//! activated abilities, tokens, cost reductions.
use crate::behavior::{ActivatedDef, CardDef, Keyword, KeywordSet};
use crate::events::EventKind;
use crate::script::*;
use crate::state::*;
use mtg_cards::CardType;
use std::sync::Arc;

const MAX_TARGET_COMBOS: usize = 60;

impl GameState {
    // ---------- selectors and targets ----------

    pub(crate) fn types_of(&self, id: ObjectId) -> mtg_cards::TypeLine {
        if self.obj(id).zone == Zone::Battlefield {
            self.chars(id).types
        } else {
            self.face_of(id).type_line.clone()
        }
    }

    /// Does object `id` match selector `s`, from the point of view of player `me` and source `src`?
    pub fn matches(&self, s: &Selector, me: PlayerId, src: Option<ObjectId>, id: ObjectId) -> bool {
        if !s.or.is_empty() {
            return s.or.iter().any(|x| self.matches(x, me, src, id));
        }
        let o = self.obj(id);
        if let Some(n) = &s.name {
            if &self.face_of(id).name != n && &self.def_of(id).name != n {
                return false;
            }
        }
        let tl = self.types_of(id);
        if !s.any_type.is_empty() && !s.any_type.iter().any(|t| tl.has(*t)) {
            return false;
        }
        if !s.all_types.iter().all(|t| tl.has(*t)) {
            return false;
        }
        if s.not_types.iter().any(|t| tl.has(*t)) {
            return false;
        }
        let changeling = self.face_of(id).keywords.has(Keyword::Changeling);
        if !s.subtypes.is_empty()
            && !s
                .subtypes
                .iter()
                .any(|st| tl.has_sub(st) || (changeling && tl.has(CardType::Creature)))
        {
            return false;
        }
        let ctrl = if o.zone == Zone::Battlefield || o.zone == Zone::Stack {
            o.controller
        } else {
            o.owner
        };
        match s.controller {
            Some(Who::You) if ctrl != me => return false,
            Some(Who::Opponents) if ctrl == me => return false,
            _ => {}
        }
        if s.other && Some(id) == src {
            return false;
        }
        if s.self_only && Some(id) != src {
            return false;
        }
        if s.remembered && !self.is_temp_remembered(id) {
            return false;
        }
        if !self.chosen_ok(s, src, id) {
            return false;
        }
        if s.basic && !tl.has_super(mtg_cards::Supertype::Basic) {
            return false;
        }
        if s.nonbasic && tl.has_super(mtg_cards::Supertype::Basic) {
            return false;
        }
        if s.snow && !tl.has_super(mtg_cards::Supertype::Snow) {
            return false;
        }
        if s.attached_by_source
            && src
                .and_then(|x| self.try_obj(x))
                .map(|x| x.attached_to != Some(id))
                .unwrap_or(true)
        {
            return false;
        }
        if let Some(m) = s.monstrous {
            if o.monstrous != m {
                return false;
            }
        }
        if let Some(sd) = s.saddled {
            if (o.saddled_turn == self.turn.number && o.saddled_turn > 0) != sd {
                return false;
            }
        }
        if s.historic
            && !(tl.has(CardType::Artifact)
                || tl.has_super(mtg_cards::Supertype::Legendary)
                || tl.has_sub("Saga"))
        {
            return false;
        }
        if let Some(t) = s.token {
            if o.is_token != t {
                return false;
            }
        }
        if let Some(mv) = s.max_mv {
            if self.face_of(id).mana_cost.mana_value() > mv {
                return false;
            }
        }
        if let Some(t) = s.tapped {
            if o.tapped != t {
                return false;
            }
        }
        if let Some(c) = s.commander {
            if o.commander.is_some() != c {
                return false;
            }
        }
        self.matches_extra(s, id, true) && self.matches_state(s, me, src, id, true)
    }

    /// Checks of the game-state selector fields (history, attachments, computed comparisons).
    pub(crate) fn matches_state(
        &self,
        s: &Selector,
        me: PlayerId,
        src: Option<ObjectId>,
        id: ObjectId,
        layered: bool,
    ) -> bool {
        let o = self.obj(id);
        if !s.not_subtypes.is_empty() {
            let tl = if layered {
                self.types_of(id)
            } else {
                self.face_of(id).type_line.clone()
            };
            let changeling =
                self.face_of(id).keywords.has(Keyword::Changeling) && tl.has(CardType::Creature);
            if s.not_subtypes.iter().any(|st| tl.has_sub(st) || changeling) {
                return false;
            }
        }
        if s.kicked.map(|k| o.kicked != k).unwrap_or(false) {
            return false;
        }
        if let Some(w) = s.was_cast {
            let from_ok = match s.cast_from.as_deref() {
                None => true,
                Some("hand") => matches!(o.cast_from, Some(Zone::Hand(_))),
                Some("graveyard") => matches!(o.cast_from, Some(Zone::Graveyard(_))),
                Some("exile") => matches!(o.cast_from, Some(Zone::Exile)),
                Some(_) => false,
            };
            let cast = (o.was_cast || o.zone == Zone::Stack) && from_ok;
            if cast != w {
                return false;
            }
        }
        if let Some(e) = s.entered_this_turn {
            let entered = o.entered_turn == self.turn.number;
            if entered != e {
                return false;
            }
        }
        if let Some(h) = s.has_counters {
            if o.counters.values().any(|&n| n > 0) != h {
                return false;
            }
        }
        if s.equipped.is_some() || s.enchanted.is_some() || s.modified.is_some() {
            let mut equipped = false;
            let mut enchanted = false;
            let mut own_aura = false;
            for &a in &self.zones.battlefield {
                let ao = self.obj(a);
                if ao.attached_to != Some(id) {
                    continue;
                }
                let tl = &self.face_of(a).type_line;
                if tl.has_sub("Equipment") {
                    equipped = true;
                }
                if tl.has_sub("Aura") {
                    enchanted = true;
                    if ao.controller == o.controller {
                        own_aura = true;
                    }
                }
            }
            let modified = equipped || own_aura || o.counters.values().any(|&n| n > 0);
            if s.equipped.map(|x| x != equipped).unwrap_or(false)
                || s.enchanted.map(|x| x != enchanted).unwrap_or(false)
                || s.modified.map(|x| x != modified).unwrap_or(false)
            {
                return false;
            }
        }
        if let Some(d) = s.damaged {
            if (o.zone == Zone::Battlefield && o.damage > 0) != d {
                return false;
            }
        }
        if s.attacked_this_combat.is_some() || s.blocked_this_combat.is_some() {
            let att = self
                .combat
                .as_ref()
                .map(|c| c.attackers.iter().any(|a| a.id == id))
                .unwrap_or(false);
            let blk = self
                .combat
                .as_ref()
                .map(|c| c.blocks.contains_key(&id))
                .unwrap_or(false);
            if s.attacked_this_combat.map(|a| a != att).unwrap_or(false)
                || s.blocked_this_combat.map(|b| b != blk).unwrap_or(false)
            {
                return false;
            }
        }
        for (stat, cmp, amount) in &s.compare_amount {
            let f = self.face_of(id);
            let v = match stat {
                crate::script::StatKind::ManaValue => f.mana_cost.mana_value() as i32,
                crate::script::StatKind::Power if layered && o.zone == Zone::Battlefield => {
                    self.chars(id).power
                }
                crate::script::StatKind::Toughness if layered && o.zone == Zone::Battlefield => {
                    self.chars(id).toughness
                }
                crate::script::StatKind::Power => f.power.unwrap_or(0),
                crate::script::StatKind::Toughness => f.toughness.unwrap_or(0),
            };
            if !cmp.test(v, self.eval_amount(amount, me, src)) {
                return false;
            }
        }
        true
    }

    /// Checks of the extended selector fields (colors, keywords, numeric comparisons, combat
    /// status, legendary). `layered`: use effective characteristics (else printed ones).
    pub(crate) fn matches_extra(&self, s: &Selector, id: ObjectId, layered: bool) -> bool {
        for (k, cmp, n) in &s.counters {
            let have = *self
                .obj(id)
                .counters
                .get(&CounterKind::named(k))
                .unwrap_or(&0);
            if !cmp.test(have, *n) {
                return false;
            }
        }
        if let Some(l) = s.legendary {
            if self
                .face_of(id)
                .type_line
                .has_super(mtg_cards::Supertype::Legendary)
                != l
            {
                return false;
            }
        }
        if s.attacking.is_some() || s.blocking.is_some() {
            let att = self
                .combat
                .as_ref()
                .map(|c| c.attackers.iter().any(|a| a.id == id))
                .unwrap_or(false);
            let blk = self
                .combat
                .as_ref()
                .map(|c| c.blocks.contains_key(&id))
                .unwrap_or(false);
            if s.attacking.map(|a| a != att).unwrap_or(false)
                || s.blocking.map(|b| b != blk).unwrap_or(false)
            {
                return false;
            }
        }
        if !s.needs_chars() {
            return true;
        }
        let f = self.face_of(id);
        let (colors, keywords, power, toughness) =
            if layered && self.obj(id).zone == Zone::Battlefield {
                let c = self.chars(id);
                (c.colors, c.keywords, c.power, c.toughness)
            } else {
                (
                    f.colors,
                    f.keywords,
                    f.power.unwrap_or(0),
                    f.toughness.unwrap_or(0),
                )
            };
        let bits = colors.0;
        if s.colors_any != 0 && bits & s.colors_any == 0 {
            return false;
        }
        if bits & s.colors_none != 0 {
            return false;
        }
        if let Some(cl) = s.colorless {
            if (bits == 0) != cl {
                return false;
            }
        }
        if let Some(m) = s.multicolor {
            if (bits.count_ones() >= 2) != m {
                return false;
            }
        }
        for (k, want) in &s.keywords {
            if keywords.has(*k) != *want {
                return false;
            }
        }
        for (stat, cmp, n) in &s.compare {
            let v = match stat {
                crate::script::StatKind::Power => power,
                crate::script::StatKind::Toughness => toughness,
                crate::script::StatKind::ManaValue => f.mana_cost.mana_value() as i32,
            };
            let n = if *n == crate::script::X_SENTINEL {
                self.x_ctx.get() as i32
            } else {
                *n
            };
            if !cmp.test(v, n) {
                return false;
            }
        }
        true
    }

    pub fn count_matching(&self, s: &Selector, me: PlayerId, src: Option<ObjectId>) -> i32 {
        self.zones
            .battlefield
            .iter()
            .filter(|&&id| self.matches_base(s, me, src, id))
            .count() as i32
    }

    /// Like `matches` but uses printed types (no layer computation) to avoid recursion in CDAs.
    pub(crate) fn matches_base(
        &self,
        s: &Selector,
        me: PlayerId,
        src: Option<ObjectId>,
        id: ObjectId,
    ) -> bool {
        if !s.or.is_empty() {
            return s.or.iter().any(|x| self.matches_base(x, me, src, id));
        }
        let o = self.obj(id);
        if let Some(n) = &s.name {
            if &self.face_of(id).name != n && &self.def_of(id).name != n {
                return false;
            }
        }
        let tl = &self.face_of(id).type_line;
        if !s.any_type.is_empty() && !s.any_type.iter().any(|t| tl.has(*t)) {
            return false;
        }
        if s.not_types.iter().any(|t| tl.has(*t)) || !s.all_types.iter().all(|t| tl.has(*t)) {
            return false;
        }
        if !s.subtypes.is_empty() && !s.subtypes.iter().any(|st| tl.has_sub(st)) {
            return false;
        }
        match s.controller {
            Some(Who::You) if o.controller != me => return false,
            Some(Who::Opponents) if o.controller == me => return false,
            _ => {}
        }
        if let Some(c) = s.commander {
            if o.commander.is_some() != c {
                return false;
            }
        }
        if s.basic && !tl.has_super(mtg_cards::Supertype::Basic) {
            return false;
        }
        if s.nonbasic && tl.has_super(mtg_cards::Supertype::Basic) {
            return false;
        }
        if s.snow && !tl.has_super(mtg_cards::Supertype::Snow) {
            return false;
        }
        if s.attached_by_source
            && src
                .and_then(|x| self.try_obj(x))
                .map(|x| x.attached_to != Some(id))
                .unwrap_or(true)
        {
            return false;
        }
        if let Some(m) = s.monstrous {
            if o.monstrous != m {
                return false;
            }
        }
        if let Some(sd) = s.saddled {
            if (o.saddled_turn == self.turn.number && o.saddled_turn > 0) != sd {
                return false;
            }
        }
        if s.historic
            && !(tl.has(CardType::Artifact)
                || tl.has_super(mtg_cards::Supertype::Legendary)
                || tl.has_sub("Saga"))
        {
            return false;
        }
        if s.token.map(|t| o.is_token != t).unwrap_or(false)
            || s.tapped.map(|t| o.tapped != t).unwrap_or(false)
        {
            return false;
        }
        if let Some(mv) = s.max_mv {
            if self.face_of(id).mana_cost.mana_value() > mv {
                return false;
            }
        }
        !(s.other && Some(id) == src)
            && !(s.self_only && Some(id) != src)
            && !(s.remembered && !self.is_temp_remembered(id))
            && self.chosen_ok(s, src, id)
            && self.matches_extra(s, id, false)
            && self.matches_state(s, me, src, id, false)
    }

    pub fn legal_targets(
        &self,
        me: PlayerId,
        spec: &TargetSpec,
        src: Option<ObjectId>,
    ) -> Vec<Target> {
        let mut out = vec![];
        let players = |opp_only: bool| -> Vec<Target> {
            self.seats
                .iter()
                .copied()
                .filter(|&p| self.alive(p) && (!opp_only || p != me))
                .map(Target::Player)
                .collect()
        };
        match spec.kind {
            TargetKind::Player => out = players(false),
            TargetKind::Opponent => out = players(true),
            TargetKind::AnyTarget => {
                for &id in &self.zones.battlefield {
                    let tl = self.types_of(id);
                    if (tl.has(CardType::Creature)
                        || tl.has(CardType::Planeswalker)
                        || tl.has(CardType::Battle))
                        && self.matches(&spec.filter, me, src, id)
                        && self.can_target(me, id)
                        && !self.kx_protected(id, src)
                    {
                        out.push(Target::Object(id));
                    }
                }
                out.extend(players(false));
            }
            TargetKind::Permanent => {
                for &id in &self.zones.battlefield {
                    if self.matches(&spec.filter, me, src, id)
                        && self.can_target(me, id)
                        && !self.kx_protected(id, src)
                    {
                        out.push(Target::Object(id));
                    }
                }
            }
            TargetKind::Spell => {
                for id in self.stack_objects() {
                    if Some(id) != src && self.matches(&spec.filter, me, src, id) {
                        out.push(Target::Object(id));
                    }
                }
            }
            TargetKind::GraveyardCard => {
                for g in &self.zones.graveyard {
                    for &id in g {
                        if self.matches(&spec.filter, me, src, id) {
                            out.push(Target::Object(id));
                        }
                    }
                }
            }
        }
        if spec.optional {
            out.push(Target::None);
        }
        out
    }

    /// All combinations of legal targets for a list of specs (capped). Empty vec = cannot be cast/put on stack.
    /// Distinct target specs may not choose the same object (rule 115.3).
    pub fn target_combos(
        &self,
        me: PlayerId,
        specs: &[TargetSpec],
        src: Option<ObjectId>,
    ) -> Vec<Vec<Target>> {
        let mut combos: Vec<Vec<Target>> = vec![vec![]];
        for spec in specs {
            let opts = self.legal_targets(me, spec, src);
            let mut next = vec![];
            for c in &combos {
                for t in &opts {
                    if *t != Target::None && c.contains(t) {
                        continue;
                    }
                    let mut n = c.clone();
                    n.push(*t);
                    next.push(n);
                    if next.len() >= MAX_TARGET_COMBOS {
                        break;
                    }
                }
            }
            combos = next;
            if combos.is_empty() {
                return vec![];
            }
        }
        combos
    }

    fn target_still_legal(
        &self,
        me: PlayerId,
        spec: &TargetSpec,
        src: Option<ObjectId>,
        t: Target,
    ) -> bool {
        match t {
            Target::None => true,
            Target::Player(p) => self.alive(p) && (spec.kind != TargetKind::Opponent || p != me),
            Target::Object(id) => {
                self.try_obj(id).is_some() && self.legal_targets(me, spec, src).contains(&t)
            }
        }
    }

    // ---------- tokens ----------

    /// Collect token specs from all definitions and append compiled token definitions.
    pub(crate) fn register_tokens(&mut self) {
        let mut defs: Vec<CardDef> = (*self.defs).clone();
        let mut i = 0;
        while i < defs.len() {
            let mut specs = vec![];
            for f in &defs[i].faces {
                let mut all: Vec<&Effect> = vec![];
                if let Some(sp) = &f.spell {
                    all.extend(sp.effects.iter());
                    for m in &sp.modes {
                        all.extend(m.1.iter());
                    }
                }
                for t in &f.triggers {
                    all.extend(t.effects.iter());
                }
                for a in &f.activated {
                    if let ActivatedDef::Ability(a) = a {
                        all.extend(a.effects.iter());
                    }
                }
                collect_tokens(&all, &mut specs);
            }
            for s in specs {
                let k = s.key();
                if !self.token_defs.contains_key(&k) {
                    self.token_defs.insert(k, defs.len() as DefIdx);
                    defs.push(compile_token(&s));
                }
            }
            i += 1;
        }
        self.defs = Arc::new(defs);
    }

    fn create_token(
        &mut self,
        spec: &TokenSpec,
        controller: PlayerId,
        tapped: bool,
    ) -> Option<ObjectId> {
        let d = *self.token_defs.get(&spec.key())?;
        let id = self.create_object(d, controller, Zone::Battlefield);
        self.obj_mut(id).is_token = true;
        self.obj_mut(id).base_pt = self.token_pt_ctx;
        self.zones.battlefield.push(id);
        self.enter_battlefield(id, controller);
        if tapped {
            self.obj_mut(id).tapped = true;
        }
        let name = spec.name.clone();
        self.emit(EventKind::TokenCreated {
            token: id,
            name,
            player: controller,
        });
        self.on_enter(id);
        Some(id)
    }

    // ---------- cost reductions ----------

    pub(crate) fn apply_cost_reductions(
        &self,
        p: PlayerId,
        card: ObjectId,
        face: u8,
        cost: mtg_cards::ManaCost,
    ) -> mtg_cards::ManaCost {
        let mut reduce = 0u32;
        for id in self.battlefield_of(p).collect::<Vec<_>>() {
            for cr in &self.face_of(id).cost_reductions {
                if !cr.self_only && self.matches_card_face(&cr.filter, id, card, face) {
                    reduce += cr.generic;
                }
            }
        }
        let f = &self.def_of(card).faces[face as usize];
        for cr in &f.cost_reductions {
            if cr.self_only {
                if let Some(c) = &cr.condition {
                    if !self.condition_holds(c, p, None) {
                        continue;
                    }
                }
                if let Some(a) = &cr.amount {
                    reduce += self.eval_amount(a, p, None).max(0) as u32;
                    continue;
                }
                if cr.per.is_none() {
                    reduce += cr.generic;
                }
                if let Some(per) = &cr.per {
                    reduce += cr.generic * self.count_matching(per, p, None) as u32;
                }
            }
        }
        cost.minus_generic(reduce)
    }

    /// Is `id` remembered by the temporary effect currently being applied?
    pub(crate) fn is_temp_remembered(&self, id: ObjectId) -> bool {
        let i = self.temp_remembered.get();
        self.temp_effects
            .get(i)
            .map(|t| t.remembered.contains(&id))
            .unwrap_or(false)
    }

    /// "Of the chosen type/color" relative to the source's choice.
    pub(crate) fn chosen_ok(&self, s: &Selector, src: Option<ObjectId>, id: ObjectId) -> bool {
        if let Some(want) = s.chosen_card {
            if self.is_chosen_card(src, id) != want {
                return false;
            }
        }
        if !s.chosen_type && !s.chosen_color {
            return true;
        }
        let Some(src) = src.and_then(|x| self.try_obj(x)) else {
            return false;
        };
        let f = self.face_of(id);
        if s.chosen_type {
            let Some(t) = &src.chosen_type else {
                return false;
            };
            if !(f.type_line.has_sub(t)
                || (f.keywords.has(Keyword::Changeling) && f.type_line.has(CardType::Creature)))
            {
                return false;
            }
        }
        if s.chosen_color {
            let Some(c) = src.chosen_color else {
                return false;
            };
            if !f.colors.contains(c) {
                return false;
            }
        }
        true
    }

    /// Is `id` one of the cards chosen for `src` (`Effect::ChooseCards`)?
    pub(crate) fn is_chosen_card(&self, src: Option<ObjectId>, id: ObjectId) -> bool {
        src.and_then(|s| self.chosen_cards.get(&s))
            .map(|v| v.contains(&id))
            .unwrap_or(false)
    }

    /// A card (face) about to be cast matches a cost-reduction filter of `src`.
    pub(crate) fn matches_card_face(
        &self,
        s: &Selector,
        src: ObjectId,
        card: ObjectId,
        face: u8,
    ) -> bool {
        if !s.or.is_empty() {
            return s
                .or
                .iter()
                .any(|x| self.matches_card_face(x, src, card, face));
        }
        if let Some(want) = s.chosen_card {
            if self.is_chosen_card(Some(src), card) != want {
                return false;
            }
        }
        let f = &self.def_of(card).faces[face as usize];
        if let Some(n) = &s.name {
            if &f.name != n && &self.def_of(card).name != n {
                return false;
            }
        }
        let tl = &f.type_line;
        if !((s.any_type.is_empty() || s.any_type.iter().any(|t| tl.has(*t)))
            && s.all_types.iter().all(|t| tl.has(*t))
            && !s.not_types.iter().any(|t| tl.has(*t))
            && (s.subtypes.is_empty() || s.subtypes.iter().any(|st| tl.has_sub(st))))
        {
            return false;
        }
        if s.legendary
            .map(|l| tl.has_super(mtg_cards::Supertype::Legendary) != l)
            .unwrap_or(false)
        {
            return false;
        }
        let bits = f.colors.0;
        if (s.colors_any != 0 && bits & s.colors_any == 0)
            || bits & s.colors_none != 0
            || s.colorless.map(|c| (bits == 0) != c).unwrap_or(false)
            || s.multicolor
                .map(|m| (bits.count_ones() >= 2) != m)
                .unwrap_or(false)
        {
            return false;
        }
        for (k, want) in &s.keywords {
            if f.keywords.has(*k) != *want {
                return false;
            }
        }
        for (stat, cmp, n) in &s.compare {
            let v = match stat {
                crate::script::StatKind::Power => f.power.unwrap_or(0),
                crate::script::StatKind::Toughness => f.toughness.unwrap_or(0),
                crate::script::StatKind::ManaValue => f.mana_cost.mana_value() as i32,
            };
            let n = if *n == crate::script::X_SENTINEL {
                self.x_ctx.get() as i32
            } else {
                *n
            };
            if !cmp.test(v, n) {
                return false;
            }
        }
        if s.not_subtypes.iter().any(|st| tl.has_sub(st)) {
            return false;
        }
        let me = self.obj(src).controller;
        self.chosen_ok_face(s, src, f) && self.matches_state(s, me, Some(src), card, false)
    }

    fn chosen_ok_face(&self, s: &Selector, src: ObjectId, f: &crate::behavior::FaceDef) -> bool {
        let o = self.obj(src);
        if s.chosen_type {
            match &o.chosen_type {
                Some(t) if f.type_line.has_sub(t) || f.keywords.has(Keyword::Changeling) => {}
                _ => return false,
            }
        }
        if s.chosen_color {
            match o.chosen_color {
                Some(c) if f.colors.contains(c) => {}
                _ => return false,
            }
        }
        true
    }

    // ---------- triggers ----------

    pub(crate) fn queue_trigger(
        &mut self,
        source: ObjectId,
        def: DefIdx,
        face: u8,
        controller: PlayerId,
        index: usize,
    ) {
        self.queue_trigger_ctx(source, def, face, controller, index, None);
    }

    /// The definition of a (possibly granted) trigger.
    pub fn trigger_def(
        &self,
        def: DefIdx,
        face: u8,
        index: usize,
        granted: &Option<Box<TriggerDef>>,
    ) -> TriggerDef {
        match granted {
            Some(t) => (**t).clone(),
            None => self.defs[def as usize].faces[face as usize].triggers[index].clone(),
        }
    }

    fn queue_trigger_ctx(
        &mut self,
        source: ObjectId,
        def: DefIdx,
        face: u8,
        controller: PlayerId,
        index: usize,
        event_player: Option<PlayerId>,
    ) {
        self.queue_trigger_full(source, def, face, controller, index, event_player, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn queue_trigger_full(
        &mut self,
        source: ObjectId,
        def: DefIdx,
        face: u8,
        controller: PlayerId,
        index: usize,
        event_player: Option<PlayerId>,
        granted: Option<Box<TriggerDef>>,
    ) {
        let tdef = self.trigger_def(def, face, index, &granted);
        if let Some(c) = &tdef.condition {
            let who = match c {
                crate::script::Condition::CasterSpellCount { .. } => {
                    event_player.unwrap_or(controller)
                }
                _ => controller,
            };
            if !self.condition_holds(c, who, self.try_obj(source).map(|_| source)) {
                return;
            }
        }
        if tdef.once_per_turn {
            let turn = self.turn.number;
            if self
                .trigger_uses
                .iter()
                .any(|u| u.0 == source && u.1 == index as u16 && u.2 == turn)
            {
                return;
            }
            self.trigger_uses.retain(|u| u.2 == turn);
            self.trigger_uses.push((source, index as u16, turn));
        }
        let times = 1 + self.extra_etb_triggers(source, controller, &tdef.event);
        for _ in 0..times {
            let text = tdef.text.clone();
            let name = self.defs[def as usize].name.clone();
            self.emit(EventKind::TriggerQueued { source, name, text });
            self.pending_triggers.push(PendingTrigger {
                source,
                def,
                face,
                controller,
                index: index as u16,
                event_player,
                event_object: self.event_object_ctx,
                event_amount: self.event_amount_ctx,
                granted: granted.clone(),
            });
        }
    }

    pub(crate) fn scan_triggers_pub(
        &mut self,
        pred: impl Fn(&GameState, ObjectId, &TriggerEvent) -> bool,
    ) {
        self.scan_triggers(pred)
    }

    fn scan_triggers(&mut self, pred: impl Fn(&GameState, ObjectId, &TriggerEvent) -> bool) {
        self.scan_triggers_ctx(pred, None)
    }

    fn scan_triggers_ctx(
        &mut self,
        pred: impl Fn(&GameState, ObjectId, &TriggerEvent) -> bool,
        event_player: Option<PlayerId>,
    ) {
        let mut hits = vec![];
        let stripped = self.stripped();
        for &id in &self.zones.battlefield {
            if stripped.contains(&id) {
                continue;
            }
            let o = self.obj(id);
            let f = self.face_of(id);
            for (i, t) in f.triggers.iter().enumerate() {
                if pred(self, id, &t.event) {
                    hits.push((id, o.def, o.face, o.controller, i));
                }
            }
        }
        // Triggers granted by static abilities of permanents and by temporary effects.
        let mut granted_hits = vec![];
        let mut grants: Vec<(
            Option<ObjectId>,
            Option<usize>,
            crate::behavior::BuffScope,
            Box<TriggerDef>,
            usize,
        )> = vec![];
        for s in self.static_sources() {
            for (k, st) in self.face_of(s).statics.iter().enumerate() {
                if let crate::behavior::StaticDef::GrantTrigger { scope, trigger } = st {
                    grants.push((Some(s), None, scope.clone(), trigger.clone(), 1000 + k));
                }
            }
        }
        for (ti, te) in self.temp_effects.iter().enumerate() {
            for (k, st) in te.statics.iter().enumerate() {
                if let crate::behavior::StaticDef::GrantTrigger { scope, trigger } = st {
                    grants.push((None, Some(ti), scope.clone(), trigger.clone(), 2000 + k));
                }
            }
        }
        for (src, ti, scope, trig, marker) in grants {
            for &id in &self.zones.battlefield {
                let in_scope = match (&scope, src, ti) {
                    (sc, Some(s), _) => self.in_scope_pub(sc, s, id),
                    (crate::behavior::BuffScope::Matching(sel), None, Some(t)) => {
                        self.temp_remembered.set(t);
                        let ok = self.matches_base(sel, self.temp_effects[t].controller, None, id);
                        self.temp_remembered.set(usize::MAX);
                        ok
                    }
                    _ => false,
                };
                if in_scope && pred(self, id, &trig.event) {
                    let o = self.obj(id);
                    granted_hits.push((id, o.def, o.face, o.controller, marker, trig.clone()));
                }
            }
        }
        // Triggered abilities of temporary effects (their source is the spell card).
        let mut effect_hits = vec![];
        for te in &self.temp_effects {
            let Some(so) = self.try_obj(te.source) else {
                continue;
            };
            for (k, st) in te.statics.iter().enumerate() {
                if let crate::behavior::StaticDef::EffectTrigger(t) = st {
                    if pred(self, te.source, &t.event) {
                        effect_hits.push((
                            te.source,
                            so.def,
                            so.face,
                            te.controller,
                            3000 + k,
                            t.clone(),
                        ));
                    }
                }
            }
        }
        for (id, d, f, c, i) in hits {
            self.queue_trigger_ctx(id, d, f, c, i, event_player);
        }
        for (id, d, f, c, i, t) in effect_hits {
            self.queue_trigger_full(id, d, f, c, i, event_player, Some(t));
        }
        for (id, d, f, c, i, t) in granted_hits {
            self.queue_trigger_full(id, d, f, c, i, event_player, Some(t));
        }
    }

    /// A permanent entered the battlefield.
    /// Add a lore counter to a saga and trigger the chapter it reaches.
    pub(crate) fn add_lore(&mut self, saga: ObjectId) {
        let kind = CounterKind::named("LORE");
        let n = {
            let o = self.obj_mut(saga);
            let e = o.counters.entry(kind).or_insert(0);
            *e += 1;
            *e
        };
        self.scan_triggers(|_, src, ev| src == saga && *ev == TriggerEvent::Chapter(n as u8));
    }

    pub(crate) fn on_enter(&mut self, entered: ObjectId) {
        if self.face_of(entered).saga_chapters > 0 {
            self.add_lore(entered);
        }
        let ctrl = self.obj(entered).controller;
        let is_land = self.face_of(entered).type_line.has(CardType::Land);
        let prev = self.event_object_ctx.replace(entered);
        self.scan_triggers_ctx(
            |st, src, ev| match ev {
                TriggerEvent::EntersSelf => src == entered,
                TriggerEvent::Enters(sel) => {
                    st.obj(src).controller == ctrl
                        && st.matches(sel, st.obj(src).controller, Some(src), entered)
                        && !(sel.other && src == entered)
                }
                TriggerEvent::LandfallYours => is_land && st.obj(src).controller == ctrl,
                _ => false,
            },
            Some(ctrl),
        );
        self.event_object_ctx = prev;
    }

    /// Additional times an entering permanent makes this trigger trigger (Panharmonicon).
    fn extra_etb_triggers(
        &self,
        source: ObjectId,
        controller: PlayerId,
        ev: &TriggerEvent,
    ) -> usize {
        if !matches!(
            ev,
            TriggerEvent::EntersSelf | TriggerEvent::Enters(_) | TriggerEvent::LandfallYours
        ) {
            return 0;
        }
        let Some(e) = self.event_object_ctx.filter(|&e| self.try_obj(e).is_some()) else {
            return 0;
        };
        if self.try_obj(source).is_none() {
            return 0;
        }
        let mut n = 0;
        for s in self.static_sources() {
            if self.obj(s).controller != controller {
                continue;
            }
            for st in &self.face_of(s).statics {
                if let crate::behavior::StaticDef::ExtraTrigger { cause, by } = st {
                    if self.matches(by, controller, Some(s), source)
                        && self.matches(cause, controller, Some(s), e)
                    {
                        n += 1;
                    }
                }
            }
        }
        n.min(8)
    }

    /// A permanent left the battlefield (to any zone).
    pub(crate) fn on_leaves(&mut self, old: &GameObject, new_id: ObjectId, to: Zone) {
        let zname = match to {
            Zone::Exile => "exile",
            Zone::Hand(_) => "hand",
            Zone::Library(_) => "library",
            Zone::Graveyard(_) => "graveyard",
            _ => "other",
        };
        let zone_ok = |want: &Option<String>| want.as_deref().map(|w| w == zname).unwrap_or(true);
        let defs = self.defs.clone();
        let def = &defs[old.def as usize];
        let face = &def.faces[(old.face as usize).min(def.faces.len() - 1)];
        let own: Vec<usize> = face
            .triggers
            .iter()
            .enumerate()
            .filter(|(_, t)| matches!(&t.event, TriggerEvent::LeavesSelf(w) if zone_ok(w)))
            .map(|(i, _)| i)
            .collect();
        let prev = self.event_object_ctx.replace(new_id);
        for i in own {
            self.queue_trigger_ctx(
                new_id,
                old.def,
                old.face,
                old.controller,
                i,
                Some(old.controller),
            );
        }
        if self.try_obj(new_id).is_some() {
            let ctrl = old.controller;
            self.scan_triggers_ctx(
                |st, src, ev| match ev {
                    TriggerEvent::Leaves { filter, to: w } => {
                        zone_ok(w) && {
                            let me = st.obj(src).controller;
                            // Controller at the time it left.
                            let ctrl_ok = match filter.controller {
                                Some(Who::You) => ctrl == me,
                                Some(Who::Opponents) => ctrl != me,
                                _ => true,
                            };
                            let f2 = crate::script::Selector {
                                controller: None,
                                ..filter.clone()
                            };
                            ctrl_ok && src != new_id && st.matches(&f2, me, Some(src), new_id)
                        }
                    }
                    _ => false,
                },
                Some(ctrl),
            );
        }
        self.event_object_ctx = prev;
    }

    /// A permanent left the battlefield to its owner's graveyard ("dies" if it was a creature).
    pub(crate) fn on_dies(&mut self, old: &GameObject, new_id: ObjectId, attachments: &[ObjectId]) {
        // "Whenever equipped/enchanted creature dies" on the attachments (still on the battlefield).
        let defs0 = self.defs.clone();
        let was_creature = defs0[old.def as usize].faces
            [(old.face as usize).min(defs0[old.def as usize].faces.len() - 1)]
        .type_line
        .has(CardType::Creature);
        if was_creature {
            for &a in attachments {
                if let Some(ao) = self.try_obj(a) {
                    let (d, f, c) = (ao.def, ao.face, ao.controller);
                    let trig: Vec<usize> = defs0[d as usize].faces[f as usize]
                        .triggers
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| t.event == TriggerEvent::AttachedDies)
                        .map(|(i, _)| i)
                        .collect();
                    for i in trig {
                        self.queue_trigger(a, d, f, c, i);
                    }
                }
            }
        }
        let defs = self.defs.clone();
        let def = &defs[old.def as usize];
        let face = &def.faces[(old.face as usize).min(def.faces.len() - 1)];
        if !face.type_line.has(CardType::Creature) {
            return;
        }
        // Leaves-the-battlefield abilities of the object itself look back in time.
        let own: Vec<usize> = face
            .triggers
            .iter()
            .enumerate()
            .filter(|(_, t)| t.event == TriggerEvent::DiesSelf)
            .map(|(i, _)| i)
            .collect();
        for i in own {
            self.queue_trigger_ctx(
                new_id,
                old.def,
                old.face,
                old.controller,
                i,
                Some(old.controller),
            );
        }
        let tl = face.type_line.clone();
        let ctrl = old.controller;
        let is_token = old.is_token;
        let prev = self.event_object_ctx.replace(new_id);
        self.scan_triggers_ctx(
            |st, src, ev| match ev {
                TriggerEvent::Dies(sel) => {
                    let me = st.obj(src).controller;
                    (sel.any_type.is_empty() || sel.any_type.iter().any(|t| tl.has(*t)))
                        && match sel.controller {
                            Some(Who::You) => ctrl == me,
                            Some(Who::Opponents) => ctrl != me,
                            _ => true,
                        }
                        && sel.token.map(|t| t == is_token).unwrap_or(true)
                        && (sel.subtypes.is_empty() || sel.subtypes.iter().any(|st| tl.has_sub(st)))
                        && sel.not_types.iter().all(|t| !tl.has(*t))
                        && sel.not_subtypes.iter().all(|t| !tl.has_sub(t))
                        && sel.all_types.iter().all(|t| tl.has(*t))
                }
                _ => false,
            },
            Some(ctrl),
        );
        self.event_object_ctx = prev;
    }

    pub(crate) fn on_cast(&mut self, caster: PlayerId, spell: ObjectId) {
        let targets = self.obj(spell).targets.clone();
        self.on_targeted(caster, true, &targets);
        self.event_object_ctx = Some(spell);
        self.on_cast_inner(caster, spell);
        self.event_object_ctx = None;
    }

    fn on_cast_inner(&mut self, caster: PlayerId, spell: ObjectId) {
        let targets: Vec<ObjectId> = self
            .obj(spell)
            .targets
            .iter()
            .filter_map(|t| match t {
                Target::Object(o) => Some(*o),
                _ => None,
            })
            .collect();
        if !targets.is_empty() {
            self.scan_triggers(|st, src, ev| match ev {
                TriggerEvent::YouCastTargetingSelf(sel) => {
                    st.obj(src).controller == caster
                        && targets.contains(&src)
                        && st.matches(sel, caster, Some(src), spell)
                }
                _ => false,
            });
        }
        self.scan_triggers(|st, src, ev| match ev {
            TriggerEvent::YouCast(sel) => {
                st.obj(src).controller == caster && st.matches(sel, caster, Some(src), spell)
            }
            _ => false,
        });
        self.scan_triggers_ctx(
            |st, src, ev| match ev {
                TriggerEvent::AnyCast(sel) => {
                    st.matches(sel, st.obj(src).controller, Some(src), spell)
                }
                _ => false,
            },
            Some(caster),
        );
        self.scan_triggers_ctx(
            |st, src, ev| match ev {
                TriggerEvent::OpponentCasts(sel) => {
                    st.obj(src).controller != caster
                        && st.matches(sel, st.obj(src).controller, Some(src), spell)
                }
                _ => false,
            },
            Some(caster),
        );
    }

    /// Generic damage triggers ("whenever a creature you control deals damage", "whenever this
    /// is dealt damage, it deals that much damage ...").
    pub(crate) fn on_damage_event(
        &mut self,
        source: ObjectId,
        t: crate::state::DamageTarget,
        n: i32,
        combat: bool,
    ) {
        if self.try_obj(source).is_none() {
            return;
        }
        let prev = (self.event_object_ctx, self.event_amount_ctx);
        self.event_object_ctx = Some(source);
        self.event_amount_ctx = Some(n);
        let event_player = match t {
            crate::state::DamageTarget::Player(p) => Some(p),
            crate::state::DamageTarget::Object(o) => self.try_obj(o).map(|x| x.controller),
        };
        self.scan_triggers_ctx(
            |st, src, ev| {
                let TriggerEvent::Damage {
                    source: ssel,
                    source_attached,
                    to_players,
                    to_objects,
                    combat: c,
                } = ev
                else {
                    return false;
                };
                if c.map(|c| c != combat).unwrap_or(false) {
                    return false;
                }
                let me = st.obj(src).controller;
                if *source_attached && st.obj(src).attached_to != Some(source) {
                    return false;
                }
                if let Some(sel) = ssel {
                    if !st.matches(sel, me, Some(src), source) {
                        return false;
                    }
                }
                match t {
                    crate::state::DamageTarget::Player(p) => match to_players {
                        None => false,
                        Some(None) | Some(Some(Who::Any)) => true,
                        Some(Some(Who::You)) => p == me,
                        Some(Some(Who::Opponents)) => p != me,
                    },
                    crate::state::DamageTarget::Object(o) => to_objects
                        .as_ref()
                        .map(|sel| st.try_obj(o).is_some() && st.matches(sel, me, Some(src), o))
                        .unwrap_or(false),
                }
            },
            event_player,
        );
        (self.event_object_ctx, self.event_amount_ctx) = prev;
    }

    /// A spell or ability with these targets was put on the stack by `by`.
    pub(crate) fn on_targeted(&mut self, by: PlayerId, is_spell: bool, targets: &[Target]) {
        let objs: Vec<ObjectId> = targets
            .iter()
            .filter_map(|t| match t {
                Target::Object(o) => Some(*o),
                _ => None,
            })
            .filter(|o| {
                self.try_obj(*o)
                    .map(|x| x.zone == Zone::Battlefield)
                    .unwrap_or(false)
            })
            .collect();
        if objs.is_empty() {
            return;
        }
        self.scan_triggers(|st, src, ev| match ev {
            TriggerEvent::BecomesTargetSelf { by: w, spells_only } => {
                objs.contains(&src)
                    && (!*spells_only || is_spell)
                    && match w {
                        None | Some(Who::Any) => true,
                        Some(Who::You) => st.obj(src).controller == by,
                        Some(Who::Opponents) => st.obj(src).controller != by,
                    }
            }
            _ => false,
        });
    }

    fn costx_choices(
        &self,
        p: PlayerId,
        cost: &crate::script::CostX,
    ) -> (Vec<ObjectId>, Vec<ObjectId>) {
        let pick = |cands: Vec<ObjectId>, n: u32| -> Vec<ObjectId> {
            let mut v = cands;
            v.sort_by_key(|&c| (self.face_of(c).mana_cost.mana_value(), c.0));
            v.truncate(n as usize);
            v
        };
        let disc = match &cost.discard {
            Some((n, sel)) => pick(
                self.hand(p)
                    .iter()
                    .copied()
                    .filter(|&c| self.matches(sel, p, None, c))
                    .collect(),
                *n,
            ),
            None => vec![],
        };
        let sac = match &cost.sacrifice {
            Some((n, sel)) => pick(
                self.battlefield_of(p)
                    .filter(|&c| self.matches(sel, p, None, c))
                    .collect(),
                *n,
            ),
            None => vec![],
        };
        (disc, sac)
    }

    pub(crate) fn costx_payable(
        &self,
        p: PlayerId,
        mana: &mtg_cards::ManaCost,
        cost: &crate::script::CostX,
    ) -> bool {
        let (d, s) = self.costx_choices(p, cost);
        (mana.mana_value() == 0 || self.find_payment(p, mana).is_some())
            && (cost.life == 0 || self.player(p).life >= cost.life as i32)
            && cost
                .discard
                .as_ref()
                .map(|(n, _)| d.len() == *n as usize)
                .unwrap_or(true)
            && cost
                .sacrifice
                .as_ref()
                .map(|(n, _)| s.len() == *n as usize)
                .unwrap_or(true)
    }

    fn pay_costx(&mut self, p: PlayerId, mana: &mtg_cards::ManaCost, cost: &crate::script::CostX) {
        let (d, s) = self.costx_choices(p, cost);
        if mana.mana_value() > 0 {
            if let Some(pay) = self.find_payment(p, mana) {
                self.pay(p, &pay);
            }
        }
        if cost.life > 0 {
            self.change_life(p, -(cost.life as i32), "paid life");
        }
        for c in d {
            let name = self.name(c);
            self.move_to(c, Zone::Graveyard(p), false);
            self.emit(EventKind::Discard {
                player: p,
                card: c,
                name,
            });
        }
        for c in s {
            let owner = self.obj(c).owner;
            self.move_to(c, Zone::Graveyard(owner), false);
        }
    }

    /// Tap a permanent; "whenever this becomes tapped" triggers if it was untapped.
    pub(crate) fn tap_permanent(&mut self, id: ObjectId) {
        if self.obj(id).tapped {
            return;
        }
        self.obj_mut(id).tapped = true;
        if self.obj(id).zone == Zone::Battlefield {
            self.scan_triggers(|_, src, ev| {
                matches!(ev, TriggerEvent::BecomesTappedSelf) && src == id
            });
        }
    }

    /// "When you cycle this card": its own triggers, from the graveyard.
    pub(crate) fn on_cycled(&mut self, card: ObjectId) {
        let Some(o) = self.try_obj(card) else {
            return;
        };
        let (d, f, c) = (o.def, o.face, o.owner);
        let idx: Vec<usize> = self
            .face_of(card)
            .triggers
            .iter()
            .enumerate()
            .filter(|(_, t)| t.event == TriggerEvent::CycledSelf)
            .map(|(i, _)| i)
            .collect();
        for i in idx {
            self.queue_trigger(card, d, f, c, i);
        }
    }

    pub(crate) fn on_life_gained(&mut self, p: PlayerId) {
        self.scan_triggers(|st, src, ev| {
            matches!(ev, TriggerEvent::YouGainLife) && st.obj(src).controller == p
        });
    }

    pub(crate) fn on_blocks(&mut self, blocker: ObjectId) {
        self.scan_triggers(|_, src, ev| matches!(ev, TriggerEvent::BlocksSelf) && src == blocker);
    }

    /// Per blocker: "whenever this becomes blocked by a creature" / "whenever this blocks a
    /// creature" with filters on both.
    pub(crate) fn on_block_pair(&mut self, attacker: ObjectId, blocker: ObjectId) {
        for (other, blocker_is_self) in [(blocker, false), (attacker, true)] {
            let prev = self.event_object_ctx.replace(other);
            self.scan_triggers(|st, src, ev| match ev {
                TriggerEvent::BlockPair {
                    attacker: a,
                    blocker: b,
                } => {
                    b.self_only == blocker_is_self && {
                        let me = st.obj(src).controller;
                        st.matches(a, me, Some(src), attacker)
                            && st.matches(b, me, Some(src), blocker)
                    }
                }
                _ => false,
            });
            self.event_object_ctx = prev;
        }
    }

    pub(crate) fn on_blocked(&mut self, attacker: ObjectId) {
        self.scan_triggers(|_, src, ev| matches!(ev, TriggerEvent::BlockedSelf) && src == attacker);
    }

    pub(crate) fn on_draw(&mut self, drawer: PlayerId) {
        if self.turn.number == 0 {
            return; // opening hands and mulligans
        }
        let nth = self.player(drawer).cards_drawn_this_turn;
        self.scan_triggers(|st, src, ev| match ev {
            TriggerEvent::YouDraw(n) => {
                st.obj(src).controller == drawer && n.map(|k| k == nth).unwrap_or(true)
            }
            _ => false,
        });
        self.scan_triggers_ctx(
            |st, src, ev| {
                matches!(ev, TriggerEvent::OpponentDraws) && st.obj(src).controller != drawer
            },
            Some(drawer),
        );
    }

    pub(crate) fn on_attack(&mut self, attacker: ObjectId) {
        self.scan_triggers(|st, src, ev| match ev {
            TriggerEvent::AttacksSelf => src == attacker,
            TriggerEvent::Attacks(sel) => {
                let c = st.obj(src).controller;
                st.matches(sel, c, Some(src), attacker)
            }
            TriggerEvent::AttachedAttacks => st.obj(src).attached_to == Some(attacker),
            _ => false,
        });
    }

    pub(crate) fn on_combat_damage_to_object(&mut self, source: ObjectId, target: ObjectId) {
        if self.try_obj(source).is_none() || self.try_obj(target).is_none() {
            return;
        }
        self.scan_triggers(|st, src, ev| match ev {
            TriggerEvent::CombatDamageSelfTo {
                to_objects: Some(sel),
                ..
            } => src == source && st.matches(sel, st.obj(src).controller, Some(src), target),
            _ => false,
        });
    }

    pub(crate) fn on_damage_to_player(&mut self, source: ObjectId) {
        if self.try_obj(source).is_none() {
            return;
        }
        self.scan_triggers(|_, src, ev| {
            matches!(ev, TriggerEvent::DamageToPlayerSelfAny) && src == source
        });
    }

    pub(crate) fn on_combat_damage_to_player(&mut self, source: ObjectId, player: PlayerId) {
        if self.try_obj(source).is_none() {
            return;
        }
        let sc = self.obj(source).controller;
        // "One or more creatures": fire once per trigger source, damaged player and damage step.
        let step = self.turn.step as u8;
        let mut once: Vec<ObjectId> = vec![];
        for s in self.zones.battlefield.clone() {
            for tr in &self.face_of(s).triggers {
                if let TriggerEvent::CombatDamageOnce(sel) = &tr.event {
                    if self.obj(s).controller == sc && self.matches(sel, sc, Some(s), source) {
                        once.push(s);
                    }
                }
            }
        }
        once.retain(|s| {
            self.combat
                .as_ref()
                .map(|c| !c.once_fired.contains(&(*s, player, step)))
                .unwrap_or(false)
        });
        if let Some(c) = self.combat.as_mut() {
            for s in &once {
                c.once_fired.push((*s, player, step));
            }
        }
        self.scan_triggers(|st, src, ev| match ev {
            TriggerEvent::CombatDamageOnce(_) => once.contains(&src),
            TriggerEvent::CombatDamageToPlayerSelf => src == source,
            TriggerEvent::CombatDamageSelfTo {
                to_player: true, ..
            } => src == source,
            TriggerEvent::CombatDamageToPlayer(sel) => {
                st.obj(src).controller == sc && st.matches(sel, sc, Some(src), source)
            }
            TriggerEvent::AttachedCombatDamageToPlayer => st.obj(src).attached_to == Some(source),
            _ => false,
        });
    }

    pub(crate) fn on_step(&mut self, step: Step) {
        let ap = self.turn.active;
        if step == Step::Untap && self.temp_effects.iter().any(|t| t.until_turn_of.is_some()) {
            let taken = self.player(ap).turns_taken;
            let before = self.temp_effects.len();
            self.temp_effects.retain(|t| {
                !(t.controller == ap && t.until_turn_of.map(|x| taken > x).unwrap_or(false))
            });
            if self.temp_effects.len() != before {
                self.bf_version += 1;
            }
        }
        if !self.delayed.is_empty() {
            let turn = self.turn.number;
            let (fire, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.delayed)
                .into_iter()
                .partition(|d| {
                    d.step == step
                        && turn >= d.from_turn
                        && (!d.controller_turn || d.controller == ap)
                });
            self.delayed = keep;
            for d in fire {
                let slot = self.delayed_fired.len() as u32;
                let (source, controller) = (d.source, d.controller);
                self.delayed_fired.push(d);
                self.zones.stack.push(StackItem::Ability(AbilityOnStack {
                    source,
                    controller,
                    kind: AbilityKind::Delayed { slot },
                    targets: vec![],
                    event_player: None,
                    event_object: None,
                    event_amount: None,
                    sacrificed: vec![],
                }));
            }
        }
        if step == Step::End && !self.at_end_step.is_empty() {
            for (id, exile) in std::mem::take(&mut self.at_end_step) {
                if self
                    .try_obj(id)
                    .map(|o| o.zone == Zone::Battlefield)
                    .unwrap_or(false)
                {
                    let owner = self.obj(id).owner;
                    self.move_to(
                        id,
                        if exile {
                            Zone::Exile
                        } else {
                            Zone::Graveyard(owner)
                        },
                        false,
                    );
                }
            }
        }
        if step == Step::Main1 {
            // Precombat main phase: each saga you control gets a lore counter.
            let sagas: Vec<ObjectId> = self
                .battlefield_of(ap)
                .filter(|&id| self.face_of(id).saga_chapters > 0)
                .collect();
            for s in sagas {
                self.add_lore(s);
            }
        }
        self.scan_triggers(|st, src, ev| match ev {
            TriggerEvent::UpkeepYours => step == Step::Upkeep && st.obj(src).controller == ap,
            TriggerEvent::EndStepYours => step == Step::End && st.obj(src).controller == ap,
            TriggerEvent::UpkeepEach => step == Step::Upkeep,
            TriggerEvent::StepOf { step: s2, who } => {
                *s2 == step
                    && match who {
                        None | Some(crate::script::Who::Any) => true,
                        Some(crate::script::Who::You) => st.obj(src).controller == ap,
                        Some(crate::script::Who::Opponents) => st.obj(src).controller != ap,
                    }
            }
            TriggerEvent::EndStepEach => step == Step::End,
            TriggerEvent::PrecombatMainYours => step == Step::Main1 && st.obj(src).controller == ap,
            TriggerEvent::BeginCombatYours => {
                step == Step::BeginCombat && st.obj(src).controller == ap
            }
            _ => false,
        });
    }

    /// Put pending triggers on the stack (APNAP order). Returns true if a decision became pending.
    pub(crate) fn stack_triggers(&mut self) -> bool {
        if self.pending_triggers.is_empty() {
            return false;
        }
        let order = self.apnap_from(self.turn.active);
        let mut list = std::mem::take(&mut self.pending_triggers);
        list.sort_by_key(|t| order.iter().position(|&p| p == t.controller).unwrap_or(99));
        while !list.is_empty() {
            let t = list.remove(0);
            if !self.alive(t.controller) {
                continue;
            }
            let tr = self.trigger_def(t.def, t.face, t.index as usize, &t.granted);
            let src = self.try_obj(t.source).map(|_| t.source);
            // (mode, targets) options; a non-modal trigger has the single mode 0.
            let mode_specs: Vec<Vec<TargetSpec>> = if tr.modes.is_empty() {
                vec![tr.targets.clone()]
            } else {
                tr.modes.iter().map(|m| m.0.clone()).collect()
            };
            let mut options = vec![];
            let mut modes = vec![];
            for (m, specs) in mode_specs.iter().enumerate() {
                let combos = if specs.is_empty() {
                    vec![vec![]]
                } else {
                    self.target_combos(t.controller, specs, src)
                };
                for c in combos {
                    options.push(c);
                    modes.push(m as u8);
                }
            }
            if options.is_empty() {
                continue; // no legal targets: the ability is removed
            }
            if options.len() == 1 {
                let c = options.into_iter().next().unwrap();
                self.push_trigger_mode(t, c, modes[0]);
                continue;
            }
            let player = t.controller;
            self.pending_triggers = list;
            self.pending = Pending::ChooseTargets {
                player,
                trigger: t,
                options,
                modes: if tr.modes.is_empty() { vec![] } else { modes },
            };
            return true;
        }
        false
    }

    pub(crate) fn push_trigger_mode(&mut self, t: PendingTrigger, targets: Vec<Target>, mode: u8) {
        self.on_targeted(t.controller, false, &targets);
        self.zones.stack.push(StackItem::Ability(AbilityOnStack {
            source: t.source,
            controller: t.controller,
            kind: AbilityKind::Triggered {
                def: t.def,
                face: t.face,
                index: t.index,
                mode,
                granted: t.granted.clone(),
            },
            targets,
            event_player: t.event_player,
            event_object: t.event_object,
            event_amount: t.event_amount,
            sacrificed: vec![],
        }));
    }

    // ---------- resolution ----------

    /// Where a spell goes when it leaves the stack: exile if it was cast with flashback.
    /// Move a card to a zone named as in `Effect::DigEx`: "hand" (its owner's), "battlefield"
    /// (under `controller`), "exile", "graveyard" (its owner's), "library:<pos>" (0 = top,
    /// -1 = bottom, k = k cards from the top of its owner's library).
    pub(crate) fn put_card(
        &mut self,
        c: ObjectId,
        to: &str,
        controller: PlayerId,
        tapped: bool,
    ) -> ObjectId {
        let owner = self.obj(c).owner;
        match to {
            "hand" => self.move_to(c, Zone::Hand(owner), false),
            "exile" => self.move_to(c, Zone::Exile, false),
            "graveyard" => self.move_to(c, Zone::Graveyard(owner), false),
            "battlefield" => {
                let n = self.move_to(c, Zone::Battlefield, false);
                self.enter_battlefield(n, controller);
                if tapped {
                    self.obj_mut(n).tapped = true;
                }
                self.on_enter(n);
                n
            }
            t => {
                let pos: i64 = t
                    .strip_prefix("library:")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                if pos < 0 {
                    return self.move_to(c, Zone::Library(owner), false);
                }
                let n = self.move_to(c, Zone::Library(owner), true);
                if pos > 0 {
                    let lib = &mut self.zones.library[owner as usize];
                    if let Some(i) = lib.iter().position(|&x| x == n) {
                        let x = lib.remove(i);
                        let at = (pos as usize).min(lib.len());
                        lib.insert(at, x);
                    }
                }
                n
            }
        }
    }

    /// Finish a dig: `picked` go to `to`, the rest of `cards` (still in a library) to `rest`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dig_finish(
        &mut self,
        r: &mut Resolution,
        cards: Vec<ObjectId>,
        picked: Vec<ObjectId>,
        to: &str,
        tapped: bool,
        rest: &str,
        random_order: bool,
    ) {
        let me = r.controller;
        for &c in &cards {
            if picked.contains(&c) && self.try_obj(c).is_some() {
                let n = self.put_card(c, to, me, tapped);
                r.previous.push(n);
            }
        }
        let mut others: Vec<ObjectId> = cards
            .into_iter()
            .filter(|c| {
                !picked.contains(c)
                    && self
                        .try_obj(*c)
                        .map(|o| matches!(o.zone, Zone::Library(_)))
                        .unwrap_or(false)
            })
            .collect();
        if random_order && others.len() > 1 {
            self.rng.shuffle("dig/rest", &mut others);
        }
        match rest {
            "library:-1" | "library:0" => {
                let top = rest == "library:0";
                // Reorder in place (the cards stay in their library).
                for &c in others.iter().rev() {
                    let owner = self.obj(c).owner;
                    let lib = &mut self.zones.library[owner as usize];
                    lib.retain(|&x| x != c);
                    if top {
                        lib.insert(0, c);
                    }
                }
                if !top {
                    for &c in &others {
                        let owner = self.obj(c).owner;
                        self.zones.library[owner as usize].push(c);
                    }
                }
            }
            z => {
                for c in others {
                    self.put_card(c, z, me, false);
                }
            }
        }
    }

    pub(crate) fn spell_exit_zone(&self, spell: ObjectId) -> Zone {
        let o = self.obj(spell);
        match o.effect_cast {
            1 => return Zone::Graveyard(o.owner),
            2 => return Zone::Exile,
            _ => {}
        }
        match o.cast_from {
            Some(Zone::Graveyard(_)) => Zone::Exile,
            _ => Zone::Graveyard(o.owner),
        }
    }

    pub(crate) fn begin_resolution(
        &mut self,
        source: ObjectId,
        def: DefIdx,
        controller: PlayerId,
        specs: &[TargetSpec],
        targets: Vec<Target>,
        x: u32,
        effects: Vec<Effect>,
        spell: Option<ObjectId>,
    ) {
        // Rule 608.2b: check targets; if all are illegal, the spell/ability doesn't resolve.
        let src = self.try_obj(source).map(|_| source);
        let mut checked = vec![];
        let mut any_legal = specs.is_empty();
        for (i, t) in targets.iter().enumerate() {
            let ok = specs
                .get(i)
                .map(|s| self.target_still_legal(controller, s, src, *t))
                .unwrap_or(true);
            if ok && *t != Target::None {
                any_legal = true;
            }
            checked.push(if ok { *t } else { Target::None });
        }
        if !specs.is_empty() && targets.iter().all(|t| *t == Target::None) {
            any_legal = true; // all targets were optional and none chosen
        }
        if !any_legal {
            let name = self.defs[def as usize].name.clone();
            self.emit(EventKind::Fizzle { card: source, name });
            if let Some(sp) = spell {
                let z = self.spell_exit_zone(sp);
                self.move_to(sp, z, false);
            }
            return;
        }
        let mut queue: Vec<(Effect, Option<PlayerId>)> =
            effects.into_iter().map(|e| (e, None)).collect();
        queue.reverse();
        let target_lki = checked
            .iter()
            .map(|t| match t {
                Target::Object(o) if self.try_obj(*o).is_some() => {
                    let ob = self.obj(*o);
                    let (pw, tg) = if ob.zone == Zone::Battlefield {
                        let c = self.chars(*o);
                        (c.power, c.toughness)
                    } else {
                        let f = self.face_of(*o);
                        (f.power.unwrap_or(0), f.toughness.unwrap_or(0))
                    };
                    (
                        Some(ob.controller),
                        pw,
                        self.face_of(*o).mana_cost.mana_value(),
                        tg,
                    )
                }
                Target::Player(p) => (Some(*p), 0, 0, 0),
                _ => (None, 0, 0, 0),
            })
            .collect();
        self.resolving = Some(Resolution {
            source,
            def,
            controller,
            targets: checked,
            x,
            queue,
            previous: std::mem::take(&mut self.next_previous),
            spell,
            awaiting: None,
            target_lki,
            event_player: None,
            event_object: None,
            event_amount: None,
            previous_accum: false,
            roll: 0,
            sacrificed: vec![],
        });
    }

    fn amount(&self, a: &Amount, r: &Resolution) -> i32 {
        match a {
            Amount::N(n) => *n,
            Amount::X => r.x as i32,
            Amount::Count(s) => self.count_matching(s, r.controller, Some(r.source)),
            Amount::TargetPower(i) => r
                .target_lki
                .get(*i as usize)
                .map(|x| x.1)
                .unwrap_or(0)
                .max(0),
            Amount::TargetToughness(i) => r
                .target_lki
                .get(*i as usize)
                .map(|x| x.3)
                .unwrap_or(0)
                .max(0),
            Amount::TargetManaValue(i) => r
                .target_lki
                .get(*i as usize)
                .map(|x| x.2 as i32)
                .unwrap_or(0),
            Amount::CountersOnSelf(k) => self
                .try_obj(r.source)
                .map(|o| *o.counters.get(&CounterKind::named(k)).unwrap_or(&0))
                .unwrap_or(0),
            Amount::EventAmount => r.event_amount.unwrap_or(0),
            Amount::EventObjectManaSpent => r
                .event_object
                .and_then(|o| self.try_obj(o))
                .map(|o| o.mana_spent as i32)
                .unwrap_or(0),
            Amount::EventPlayerHandSize => r
                .event_player
                .map(|p| self.hand(p).len() as i32)
                .unwrap_or(0),
            Amount::SacrificedPower | Amount::SacrificedManaValue | Amount::SacrificedToughness => {
                let v = if r.sacrificed.is_empty() {
                    self.try_obj(r.source)
                        .map(|o| o.sac_lki.clone())
                        .unwrap_or_default()
                } else {
                    r.sacrificed.clone()
                };
                v.iter()
                    .map(|&(pw, mv, tg)| match a {
                        Amount::SacrificedPower => pw.max(0),
                        Amount::SacrificedToughness => tg.max(0),
                        _ => mv as i32,
                    })
                    .sum()
            }
            Amount::RollResult => r.roll,
            Amount::TargetHandSize(i) => match r.targets.get(*i as usize) {
                Some(Target::Player(p)) => self.hand(*p).len() as i32,
                _ => 0,
            },
            Amount::PreviousCount => r.previous.len() as i32,
            Amount::PreviousMatching(sel) => r
                .previous
                .iter()
                .filter(|&&o| {
                    self.try_obj(o).is_some() && self.matches(sel, r.controller, Some(r.source), o)
                })
                .count() as i32,
            Amount::PreviousNonland => r
                .previous
                .iter()
                .filter(|&&o| {
                    self.try_obj(o).is_some()
                        && !self.face_of(o).type_line.has(mtg_cards::CardType::Land)
                })
                .count() as i32,
            Amount::EventObjectPower => r
                .event_object
                .filter(|&o| self.try_obj(o).is_some())
                .map(|o| self.chars(o).power.max(0))
                .unwrap_or(0),
            Amount::EventObjectToughness => r
                .event_object
                .filter(|&o| self.try_obj(o).is_some())
                .map(|o| self.chars(o).toughness.max(0))
                .unwrap_or(0),
            Amount::EventObjectManaValue => r
                .event_object
                .filter(|&o| self.try_obj(o).is_some())
                .map(|o| self.face_of(o).mana_cost.mana_value() as i32)
                .unwrap_or(0),
            Amount::PreviousManaValue => r
                .previous
                .iter()
                .filter(|&&o| self.try_obj(o).is_some())
                .map(|&o| self.face_of(o).mana_cost.mana_value() as i32)
                .sum(),
            Amount::PreviousPower => r
                .previous
                .iter()
                .filter(|&&o| self.try_obj(o).is_some())
                .map(|&o| self.chars(o).power.max(0))
                .sum(),
            Amount::Math { amount, op, n } => Amount::apply_op(op, self.amount(amount, r), *n),
            Amount::Sum(a, b) => self.amount(a, r) + self.amount(b, r),
            Amount::Product(a, b) => self.amount(a, r) * self.amount(b, r),
            other => self.eval_amount(other, r.controller, Some(r.source)),
        }
    }

    /// Amounts that need no resolution context (statics, conditions).
    pub(crate) fn eval_amount(&self, a: &Amount, me: PlayerId, src: Option<ObjectId>) -> i32 {
        let src_obj = src.and_then(|s| self.try_obj(s));
        match a {
            Amount::N(n) => *n,
            Amount::Count(sel) => self.count_matching(sel, me, src),
            Amount::CountersOnSelf(k) => src_obj
                .map(|o| *o.counters.get(&CounterKind::named(k)).unwrap_or(&0))
                .unwrap_or(0),
            Amount::CountZone { zone, filter } => {
                let mut n = 0;
                for p in self.seats.clone() {
                    let cards: &Vec<ObjectId> = match zone.as_str() {
                        "graveyard" => &self.zones.graveyard[p as usize],
                        "library" => &self.zones.library[p as usize],
                        _ => &self.zones.hand[p as usize],
                    };
                    n += cards
                        .iter()
                        .filter(|&&c| self.matches_base(filter, me, src, c))
                        .count() as i32;
                }
                n
            }
            Amount::SourceToughness => src
                .filter(|s| {
                    self.try_obj(*s)
                        .map(|o| o.zone == Zone::Battlefield)
                        .unwrap_or(false)
                })
                .map(|s| self.chars(s).toughness)
                .unwrap_or(0),
            Amount::SourcePower => src
                .filter(|s| {
                    self.try_obj(*s)
                        .map(|o| o.zone == Zone::Battlefield)
                        .unwrap_or(false)
                })
                .map(|s| self.chars(s).power)
                .unwrap_or(0),
            Amount::YourLife => self.player(me).life,
            Amount::LifeGainedThisTurn => self.player(me).life_gained_this_turn as i32,
            Amount::EventAmount
            | Amount::TargetHandSize(_)
            | Amount::RollResult
            | Amount::PreviousCount
            | Amount::PreviousManaValue
            | Amount::PreviousPower
            | Amount::EventObjectPower
            | Amount::EventObjectManaValue
            | Amount::EventObjectToughness
            | Amount::TargetToughness(_) => 0,
            Amount::YourCounters(k) => *self.player(me).counters.get(k).unwrap_or(&0) as i32,
            Amount::AttackersThisTurn => self.player(me).attackers_this_turn as i32,
            Amount::TimesKicked => src_obj.map(|o| o.kick_times as i32).unwrap_or(0),
            Amount::PreviousNonland | Amount::PreviousMatching(_) => 0,
            Amount::ManaSpent => src_obj.map(|o| o.mana_spent as i32).unwrap_or(0),
            Amount::ColorsSpent => src_obj
                .map(|o| o.colors_spent.count_ones() as i32)
                .unwrap_or(0),
            Amount::EventObjectManaSpent | Amount::EventPlayerHandSize => 0,
            Amount::OpponentsStat(k) => {
                let opps: Vec<PlayerId> = self
                    .players
                    .iter()
                    .enumerate()
                    .filter(|(i, pl)| *i as PlayerId != me && !pl.lost)
                    .map(|(i, _)| i as PlayerId)
                    .collect();
                let vals = opps.iter().map(|&o| match k.as_str() {
                    "poison" => self.player(o).poison as i32,
                    "graveyard" => self.zones.graveyard[o as usize].len() as i32,
                    _ => self.player(o).life,
                });
                if k == "life" {
                    vals.min().unwrap_or(0)
                } else {
                    vals.max().unwrap_or(0)
                }
            }
            Amount::SacrificedPower | Amount::SacrificedManaValue | Amount::SacrificedToughness => {
                0
            }
            Amount::Opponents => self
                .seats
                .iter()
                .filter(|&&q| q != me && !self.player(q).lost)
                .count() as i32,
            Amount::Compare {
                amount,
                cmp,
                n,
                yes,
                no,
            } => {
                if cmp.test(self.eval_amount(amount, me, src), *n) {
                    *yes
                } else {
                    *no
                }
            }
            Amount::Math { amount, op, n } => {
                Amount::apply_op(op, self.eval_amount(amount, me, src), *n)
            }
            Amount::Sum(a, b) => self.eval_amount(a, me, src) + self.eval_amount(b, me, src),
            Amount::Product(a, b) => self.eval_amount(a, me, src) * self.eval_amount(b, me, src),
            Amount::Domain => {
                let mut n = 0;
                for t in ["Plains", "Island", "Swamp", "Mountain", "Forest"] {
                    if self.battlefield_of(me).any(|l| {
                        let tl = self.types_of(l);
                        tl.has(CardType::Land) && tl.has_sub(t)
                    }) {
                        n += 1;
                    }
                }
                n
            }
            Amount::GraveyardCardTypes => {
                let mut seen: Vec<CardType> = vec![];
                for &c in &self.zones.graveyard[me as usize] {
                    for t in &self.face_of(c).type_line.types {
                        if !seen.contains(t) {
                            seen.push(*t);
                        }
                    }
                }
                seen.len() as i32
            }
            Amount::DrawnThisTurn => self.player(me).cards_drawn_this_turn as i32,
            Amount::OpponentsLifeLostThisTurn => self
                .seats
                .iter()
                .filter(|&&q| q != me)
                .map(|&q| self.player(q).life_lost_this_turn as i32)
                .sum(),
            Amount::Party => {
                // Largest set of distinct party roles filled by distinct creatures.
                let roles = ["Cleric", "Rogue", "Warrior", "Wizard"];
                let masks: Vec<u8> = self
                    .battlefield_of(me)
                    .filter(|&c| self.is_creature(c))
                    .map(|c| {
                        let tl = self.types_of(c);
                        let all = self.face_of(c).keywords.has(Keyword::Changeling);
                        roles
                            .iter()
                            .enumerate()
                            .filter(|(_, r)| all || tl.has_sub(r))
                            .fold(0u8, |m, (i, _)| m | (1 << i))
                    })
                    .filter(|&m| m != 0)
                    .collect();
                fn best(masks: &[u8], used: u8) -> i32 {
                    match masks.split_first() {
                        None => 0,
                        Some((&m, rest)) => {
                            let mut b = best(rest, used);
                            for i in 0..4 {
                                if m & (1 << i) != 0 && used & (1 << i) == 0 {
                                    b = b.max(1 + best(rest, used | (1 << i)));
                                }
                            }
                            b
                        }
                    }
                }
                best(&masks, 0)
            }
            Amount::EnteredThisTurn { to, from, filter } => {
                let zk = |z: &Zone| -> &'static str {
                    match z {
                        Zone::Battlefield => "battlefield",
                        Zone::Graveyard(_) => "graveyard",
                        Zone::Exile => "exile",
                        Zone::Hand(_) => "hand",
                        Zone::Stack => "stack",
                        Zone::Library(_) => "library",
                        _ => "other",
                    }
                };
                self.zone_log
                    .iter()
                    .filter(|e| {
                        zk(&e.to) == to
                            && from.as_deref().map(|f| zk(&e.from) == f).unwrap_or(true)
                            && e.from != e.to
                    })
                    .filter(|e| {
                        let d = &self.defs[e.def as usize];
                        let f = &d.faces[(e.face as usize).min(d.faces.len() - 1)];
                        let tl = &f.type_line;
                        let ctrl = if to == "stack" || zk(&e.from) == "battlefield" {
                            e.controller
                        } else {
                            e.owner
                        };
                        (filter.any_type.is_empty() || filter.any_type.iter().any(|t| tl.has(*t)))
                            && filter.all_types.iter().all(|t| tl.has(*t))
                            && !filter.not_types.iter().any(|t| tl.has(*t))
                            && (filter.subtypes.is_empty()
                                || filter.subtypes.iter().any(|s| tl.has_sub(s)))
                            && !filter.not_subtypes.iter().any(|s| tl.has_sub(s))
                            && filter.token.map(|t| t == e.is_token).unwrap_or(true)
                            && match filter.controller {
                                Some(Who::You) => ctrl == me,
                                Some(Who::Opponents) => ctrl != me,
                                _ => true,
                            }
                    })
                    .count() as i32
            }
            Amount::IfKicked(a, b) => {
                if src_obj.map(|o| o.kicked).unwrap_or(false) {
                    *a
                } else {
                    *b
                }
            }
            Amount::Devotion(bits) => self
                .battlefield_of(me)
                .map(|id| {
                    let mc = &self.face_of(id).mana_cost;
                    mtg_cards::Color::ALL
                        .iter()
                        .filter(|c| bits & c.bit() != 0)
                        .map(|c| mc.pips(*c) as i32)
                        .sum::<i32>()
                })
                .sum(),
            _ => 0,
        }
    }

    fn players_of(
        &self,
        who: &PlayerRef,
        r: &Resolution,
        bound: Option<PlayerId>,
    ) -> Vec<PlayerId> {
        if let Some(p) = bound {
            // A bound player stands for the expanded "each player/opponent" or the loop player.
            if matches!(
                who,
                PlayerRef::EachOpponent | PlayerRef::EachPlayer | PlayerRef::Iterated
            ) {
                return vec![p];
            }
        }
        match who {
            PlayerRef::Iterated => vec![],
            PlayerRef::You => vec![r.controller],
            PlayerRef::EachOpponent => self.opponents(r.controller),
            PlayerRef::EachPlayer => self
                .apnap_from(self.turn.active)
                .into_iter()
                .chain(
                    self.seats
                        .iter()
                        .copied()
                        .filter(|&p| self.alive(p) && self.player(p).kind == PlayerKind::Dummy),
                )
                .collect(),
            PlayerRef::EventPlayer => r
                .event_player
                .into_iter()
                .filter(|&p| self.alive(p))
                .collect(),
            PlayerRef::Target(i) => match r.targets.get(*i as usize) {
                Some(Target::Player(p)) => vec![*p],
                // The object may have left (e.g. exiled first): use its last known controller.
                Some(Target::Object(o)) => self
                    .try_obj(*o)
                    .map(|x| x.controller)
                    .or_else(|| r.target_lki.get(*i as usize).and_then(|x| x.0))
                    .into_iter()
                    .filter(|&p| self.alive(p))
                    .collect(),
                _ => vec![],
            },
        }
    }

    pub(crate) fn objects_of(&self, what: &ObjRef, r: &Resolution) -> Vec<ObjectId> {
        match what {
            ObjRef::Target(i) => match r.targets.get(*i as usize) {
                Some(Target::Object(o)) if self.try_obj(*o).is_some() => vec![*o],
                _ => vec![],
            },
            ObjRef::This => {
                if self
                    .try_obj(r.source)
                    .map(|o| o.zone == Zone::Battlefield)
                    .unwrap_or(false)
                {
                    vec![r.source]
                } else {
                    vec![]
                }
            }
            ObjRef::Each(sel) => self
                .zones
                .battlefield
                .iter()
                .copied()
                .filter(|&id| self.matches(sel, r.controller, Some(r.source), id))
                .collect(),
            ObjRef::Attached => self
                .try_obj(r.source)
                .and_then(|o| o.attached_to)
                .into_iter()
                .collect(),
            ObjRef::SelfCard => self
                .try_obj(r.source)
                .filter(|o| o.zone != Zone::Stack)
                .map(|o| o.id)
                .into_iter()
                .collect(),
            ObjRef::EventObject => r
                .event_object
                .filter(|&o| self.try_obj(o).is_some())
                .into_iter()
                .collect(),
            ObjRef::Previous => r
                .previous
                .iter()
                .copied()
                .filter(|&id| self.try_obj(id).is_some())
                .collect(),
            ObjRef::Chosen => self
                .chosen_cards
                .get(&r.source)
                .into_iter()
                .flatten()
                .copied()
                .filter(|&id| self.try_obj(id).is_some())
                .collect(),
        }
    }

    /// Continue the current resolution until it finishes or needs a decision.
    pub(crate) fn continue_resolution(&mut self) {
        loop {
            if self.pending != Pending::None || self.result.is_some() {
                return;
            }
            let Some(mut r) = self.resolving.take() else {
                return;
            };
            let Some((e, bound)) = r.queue.pop() else {
                if !self.chosen_cards.is_empty() {
                    // Choices of objects that no longer exist are forgotten.
                    let objs = &self.objects;
                    self.chosen_cards.retain(|k, _| objs.contains_key(k));
                }
                if let Some(sp) = r.spell {
                    if self
                        .try_obj(sp)
                        .map(|o| o.zone == Zone::Stack)
                        .unwrap_or(false)
                    {
                        let z = self.spell_exit_zone(sp);
                        let new = self.move_to(sp, z, false);
                        // Temporary effects of this spell keep a living source object.
                        for te in self.temp_effects.iter_mut() {
                            if te.source == sp {
                                te.source = new;
                            }
                        }
                    }
                }
                return;
            };
            self.exec(&mut r, e, bound);
            self.resolving = Some(r);
        }
    }

    fn choose(
        &mut self,
        r: &mut Resolution,
        player: PlayerId,
        purpose: &str,
        options: Vec<ObjectId>,
        min: u32,
        max: u32,
        aw: Awaiting,
    ) {
        let max = max.min(options.len() as u32);
        let min = min.min(max);
        if max == 0 {
            // Nothing to choose: run the continuation with no picks.
            r.awaiting = Some(aw);
            self.resolving = Some(r.clone());
            self.finish_choice(vec![]);
            *r = self.resolving.take().unwrap_or_else(|| r.clone());
            return;
        }
        r.awaiting = Some(aw);
        self.pending = Pending::Choose {
            player,
            purpose: purpose.into(),
            options,
            min,
            max,
            picked: vec![],
        };
    }

    fn exec(&mut self, r: &mut Resolution, e: Effect, bound: Option<PlayerId>) {
        self.x_ctx.set(r.x);
        let src_name = self.defs[r.def as usize].name.clone();
        if self.config.record_events {
            self.emit(EventKind::EffectApplied {
                source_name: src_name,
                effect: describe(&e),
            });
        }
        // Expand multi-player effects into one effect per player, in APNAP order.
        let multi =
            |who: &PlayerRef| matches!(who, PlayerRef::EachOpponent | PlayerRef::EachPlayer);
        match &e {
            Effect::Discard { who, .. } | Effect::Sacrifice { who, .. }
                if bound.is_none() && multi(who) =>
            {
                let ps = self.players_of(who, r, None);
                for p in ps.into_iter().rev() {
                    r.queue.push((e.clone(), Some(p)));
                }
                // "For each card discarded this way": every player's cards are remembered.
                r.previous.clear();
                r.previous_accum = true;
                return;
            }
            Effect::ChooseOne { who, .. } if bound.is_none() && multi(who) => {
                r.previous_accum = false;
                let ps = self.players_of(who, r, None);
                for p in ps.into_iter().rev() {
                    r.queue.push((e.clone(), Some(p)));
                }
                return;
            }
            Effect::ChooseCards { who, each_type, .. }
                if !(bound.is_some() && multi(who)) || each_type.len() > 1 =>
            {
                // A new choice replaces the source's chosen cards; then each chooser (APNAP)
                // makes one choice per listed card type.
                r.previous_accum = false;
                let fresh = !(bound.is_some() && multi(who));
                if fresh {
                    self.chosen_cards.insert(r.source, vec![]);
                    if let Effect::ChooseCards { remember: true, .. } = &e {
                        r.previous.clear();
                    }
                }
                let ps = self.players_of(who, r, bound);
                let types: Vec<Option<CardType>> = if each_type.is_empty() {
                    vec![None]
                } else {
                    each_type.iter().copied().map(Some).collect()
                };
                for p in ps.into_iter().rev() {
                    for t in types.iter().rev() {
                        let mut c = e.clone();
                        if let Effect::ChooseCards { who, each_type, .. } = &mut c {
                            // Already expanded: bound to this chooser, no further clearing.
                            *who = PlayerRef::EachPlayer;
                            *each_type = t.into_iter().copied().collect();
                        }
                        r.queue.push((c, Some(p)));
                    }
                }
                return;
            }
            Effect::Discard { .. } | Effect::Sacrifice { .. } => {
                if !r.previous_accum {
                    r.previous.clear();
                }
            }
            _ => r.previous_accum = false,
        }
        match e {
            Effect::ChooseOne {
                who,
                options,
                fallback,
                random,
                bind,
            } => {
                let Some(&p) = self.players_of(&who, r, bound).first() else {
                    return;
                };
                let bound = if bind { Some(p) } else { bound };
                let options: Vec<(String, Vec<Effect>)> = options
                    .into_iter()
                    .filter(|o| self.option_available(&o.1, r))
                    .collect();
                let pick = if options.is_empty() {
                    Some(fallback)
                } else if random {
                    use rand::Rng;
                    let i = self.rng.stream("choose").gen_range(0..options.len());
                    Some(options[i].1.clone())
                } else if options.len() == 1 || self.player(p).kind != PlayerKind::Active {
                    Some(options[0].1.clone())
                } else {
                    None
                };
                match pick {
                    Some(effs) => {
                        for e in effs.into_iter().rev() {
                            r.queue.push((e, bound));
                        }
                    }
                    None => {
                        let prompt = format!("choose: {}", options[0].0);
                        r.awaiting = Some(Awaiting::ChooseOne {
                            player: p,
                            bound,
                            options,
                        });
                        self.pending = Pending::YesNo { player: p, prompt };
                    }
                }
            }
            Effect::SetPrevious { ids } => r.previous = ids,
            Effect::ToGraveyard { what } => {
                for o in self.objects_of(&what, r) {
                    // Cards outside the battlefield and the stack (library, hand, exile).
                    if !matches!(
                        self.obj(o).zone,
                        Zone::Stack | Zone::Battlefield | Zone::Graveyard(_)
                    ) {
                        let owner = self.obj(o).owner;
                        self.move_to(o, Zone::Graveyard(owner), false);
                    }
                }
            }
            Effect::TwoPiles {
                what,
                chooser,
                chosen,
                unchosen,
            } => {
                let mut objs = self.objects_of(&what, r);
                if objs.is_empty() {
                    return;
                }
                // Fixed-rule separation: the highest mana value card alone.
                objs.sort_by_key(|&o| std::cmp::Reverse(self.face_of(o).mana_cost.mana_value()));
                let a = vec![objs[0]];
                let b: Vec<ObjectId> = objs[1..].to_vec();
                let p = self.players_of(&chooser, r, bound).first().copied();
                match p {
                    Some(p) if self.player(p).kind == PlayerKind::Active => {
                        let names: Vec<String> = a.iter().map(|&o| self.name(o)).collect();
                        let others: Vec<String> = b.iter().map(|&o| self.name(o)).collect();
                        let prompt = format!(
                            "choose pile: {} (the other pile: {})",
                            names.join(", "),
                            if others.is_empty() {
                                "empty".to_string()
                            } else {
                                others.join(", ")
                            }
                        );
                        r.awaiting = Some(Awaiting::TwoPiles {
                            a,
                            b,
                            chosen,
                            unchosen,
                            bound,
                        });
                        self.pending = Pending::YesNo { player: p, prompt };
                    }
                    _ => {
                        // A goldfish chooser takes the bigger pile.
                        push_piles(r, b, a, chosen, unchosen, bound);
                    }
                }
            }
            Effect::SacrificeAll { filter } => {
                let objs: Vec<ObjectId> = self
                    .zones
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|&id| self.matches(&filter, r.controller, Some(r.source), id))
                    .collect();
                for o in objs {
                    if self.try_obj(o).map(|x| x.zone) == Some(Zone::Battlefield) {
                        let owner = self.obj(o).owner;
                        self.move_to(o, Zone::Graveyard(owner), false);
                    }
                }
            }
            Effect::ChooseCards {
                zone,
                filter,
                n,
                min,
                own,
                of,
                each_type,
                random,
                harmful,
                remember,
                ..
            } => {
                let Some(p) = bound else {
                    return;
                };
                let n = self.amount(&n, r).max(0) as u32;
                let min = (self.amount(&min, r).max(0) as u32).min(n);
                let of: Option<Vec<PlayerId>> = of.map(|o| self.players_of(&o, r, bound));
                let pool: Vec<ObjectId> = match zone.as_str() {
                    "battlefield" => self.zones.battlefield.clone(),
                    "hand" => self.zones.hand.concat(),
                    "graveyard" => self.zones.graveyard.concat(),
                    "exile" => self.zones.exile.clone(),
                    _ => vec![],
                };
                let opts: Vec<ObjectId> = pool
                    .into_iter()
                    .filter(|&id| {
                        let c = self.obj(id).controller;
                        self.matches(&filter, r.controller, Some(r.source), id)
                            && (!own || c == p)
                            && of.as_ref().map(|v| v.contains(&c)).unwrap_or(true)
                            && each_type.iter().all(|t| self.types_of(id).has(*t))
                    })
                    .collect();
                if n == 0 || opts.is_empty() {
                    return;
                }
                if random || self.player(p).kind != PlayerKind::Active {
                    // At random (or a goldfish chooser: the first ones by a fixed order).
                    let mut picks = opts;
                    if random {
                        self.rng.shuffle("choose", &mut picks);
                    }
                    picks.truncate(n as usize);
                    self.add_chosen(r, picks, remember);
                    return;
                }
                let purpose = if harmful {
                    "choose (harmful)"
                } else {
                    "choose (helpful)"
                };
                self.choose(
                    r,
                    p,
                    purpose,
                    opts,
                    min,
                    n,
                    Awaiting::ChooseCards {
                        player: p,
                        remember,
                    },
                );
            }
            Effect::Draw { who, n } => {
                let n = self.amount(&n, r).max(0) as u32;
                for p in self.players_of(&who, r, bound) {
                    if self.player(p).kind == PlayerKind::Active {
                        self.draw(p, n);
                    }
                }
            }
            Effect::Discard { who, n } => {
                let n = self.amount(&n, r).max(0) as u32;
                if let Some(&p) = self.players_of(&who, r, bound).first() {
                    let hand = self.hand(p).to_vec();
                    self.choose(r, p, "discard", hand, n, n, Awaiting::Discard { player: p });
                }
            }
            Effect::GainLife { who, n } => {
                let n = self.amount(&n, r);
                for p in self.players_of(&who, r, bound) {
                    self.change_life(p, n, "gained life");
                }
            }
            Effect::LoseLife { who, n } => {
                let n = self.amount(&n, r);
                for p in self.players_of(&who, r, bound) {
                    self.change_life(p, -n, "lost life");
                }
            }
            Effect::DamageTarget { target, n } => {
                let n = self.amount(&n, r);
                match r.targets.get(target as usize).copied() {
                    Some(Target::Player(p)) => {
                        self.deal_damage(r.source, DamageTarget::Player(p), n, false)
                    }
                    Some(Target::Object(o)) => {
                        self.deal_damage(r.source, DamageTarget::Object(o), n, false)
                    }
                    _ => {}
                }
            }
            Effect::DamagePlayers { who, n } => {
                let n = self.amount(&n, r);
                for p in self.players_of(&who, r, bound) {
                    self.deal_damage(r.source, DamageTarget::Player(p), n, false);
                }
            }
            Effect::DamageEach { filter, n } => {
                let n = self.amount(&n, r);
                let objs = self.objects_of(&ObjRef::Each(filter), r);
                for o in objs {
                    self.deal_damage(r.source, DamageTarget::Object(o), n, false);
                }
            }
            Effect::If {
                condition,
                effects,
                otherwise,
            } => {
                let holds = match &condition {
                    crate::script::Condition::DefinedMatches {
                        what,
                        filter,
                        min,
                        max,
                    } => {
                        let src = self.try_obj(r.source).map(|_| r.source);
                        let n = self
                            .objects_of(what, r)
                            .into_iter()
                            .filter(|&o| {
                                self.try_obj(o).is_some()
                                    && self.matches_base(filter, r.controller, src, o)
                            })
                            .count() as u32;
                        n >= *min && max.map(|m| n <= m).unwrap_or(true)
                    }
                    crate::script::Condition::AmountIn { amount, min, max } => {
                        let n = self.amount(amount, r).max(0) as u32;
                        n >= *min && max.map(|m| n <= m).unwrap_or(true)
                    }
                    c => self.condition_holds(
                        c,
                        r.controller,
                        self.try_obj(r.source).map(|_| r.source),
                    ),
                };
                let chosen = if holds { effects } else { otherwise };
                for e in chosen.into_iter().rev() {
                    r.queue.push((e, bound));
                }
            }
            Effect::TempStatic {
                statics,
                remember,
                until_eot,
                until_next_turn,
            } => {
                let remembered = match &remember {
                    Some(w) => self.objects_of(w, r),
                    None => vec![],
                };
                let te = crate::state::TempEffect {
                    controller: r.controller,
                    source: r.source,
                    statics,
                    remembered,
                    until_eot,
                    until_turn_of: until_next_turn.then(|| self.player(r.controller).turns_taken),
                    count: 1,
                };
                match self.temp_effects.iter_mut().find(|x| {
                    x.controller == te.controller
                        && x.source == te.source
                        && x.statics == te.statics
                        && x.remembered == te.remembered
                        && x.until_eot == te.until_eot
                        && x.until_turn_of == te.until_turn_of
                }) {
                    Some(x) => x.count += 1,
                    None => self.temp_effects.push(te),
                }
                self.bf_version += 1;
            }
            Effect::CopyToken {
                what,
                n,
                tapped,
                haste,
                nonlegendary,
                at_eot,
            } => {
                let n = self.amount(&n, r).clamp(0, 50);
                let originals = self.objects_of(&what, r);
                r.previous.clear();
                for o in originals {
                    let (def, face) = (self.obj(o).def, self.obj(o).face);
                    let mut total = n;
                    let mut i = 0;
                    while i < total.min(50) {
                        i += 1;
                        let id = self.create_object(def, r.controller, Zone::Battlefield);
                        self.obj_mut(id).is_token = true;
                        self.obj_mut(id).face = face;
                        self.obj_mut(id).nonlegendary = nonlegendary;
                        self.zones.battlefield.push(id);
                        self.enter_battlefield(id, r.controller);
                        if i == 1 {
                            total = self.modified_quantity(id, None, n);
                        }
                        if tapped {
                            self.obj_mut(id).tapped = true;
                        }
                        if haste {
                            let mut ks = KeywordSet::default();
                            ks.insert(Keyword::Haste);
                            self.eot_pumps.push(EotPump {
                                object: id,
                                power: 0,
                                toughness: 0,
                                keywords: ks,
                            });
                        }
                        if let Some(w) = &at_eot {
                            self.at_end_step.push((id, w == "exile"));
                        }
                        let name = self.name(id);
                        self.emit(EventKind::TokenCreated {
                            token: id,
                            name,
                            player: r.controller,
                        });
                        self.on_enter(id);
                        r.previous.push(id);
                    }
                }
            }
            Effect::ImpulseExile { n, duration } => {
                let n = self.amount(&n, r).max(0) as usize;
                let p = r.controller;
                r.previous.clear();
                for _ in 0..n {
                    let Some(&top) = self.zones.library[p as usize].first() else {
                        break;
                    };
                    let id = self.move_to(top, Zone::Exile, false);
                    r.previous.push(id);
                    if duration <= 2 {
                        let (t, tt) = (self.turn.number, self.player(p).turns_taken);
                        self.playable_exile.push((id, p, t, tt, duration));
                    }
                }
            }
            Effect::GainControl {
                what,
                until_eot,
                untap,
                haste,
            } => {
                let me = r.controller;
                let turn = self.turn.number;
                for o in self.objects_of(&what, r) {
                    if self.obj(o).zone != Zone::Battlefield {
                        continue;
                    }
                    let prev = self.obj(o).controller;
                    if prev != me {
                        if until_eot {
                            self.control_until_eot.push((o, prev));
                        }
                        let ob = self.obj_mut(o);
                        ob.controller = me;
                        ob.controlled_since = turn;
                    }
                    if untap {
                        self.obj_mut(o).tapped = false;
                    }
                    if haste {
                        let mut ks = KeywordSet::default();
                        ks.insert(Keyword::Haste);
                        self.eot_pumps.push(EotPump {
                            object: o,
                            power: 0,
                            toughness: 0,
                            keywords: ks,
                        });
                    }
                }
                self.bf_version += 1;
            }
            Effect::Delayed {
                step,
                next_turn,
                controller_turn,
                remember,
                effects,
            } => {
                let remembered = match &remember {
                    Some(w) => self.objects_of(w, r),
                    None => vec![],
                };
                let step = match step.as_str() {
                    "end" => Step::End,
                    "end_combat" => Step::EndCombat,
                    _ => Step::Upkeep,
                };
                self.delayed.push(crate::state::DelayedTrigger {
                    controller: r.controller,
                    source: r.source,
                    def: r.def,
                    step,
                    from_turn: self.turn.number + next_turn as u32,
                    controller_turn,
                    remembered,
                    effects,
                });
            }
            Effect::Fight { a, b } => {
                let xs: Vec<ObjectId> = self
                    .objects_of(&a, r)
                    .into_iter()
                    .filter(|&o| self.obj(o).zone == Zone::Battlefield && self.is_creature(o))
                    .collect();
                let ys: Vec<ObjectId> = self
                    .objects_of(&b, r)
                    .into_iter()
                    .filter(|&o| self.obj(o).zone == Zone::Battlefield && self.is_creature(o))
                    .collect();
                for &x in &xs {
                    for &y in &ys {
                        if x == y {
                            continue;
                        }
                        let (px, py) = (self.chars(x).power.max(0), self.chars(y).power.max(0));
                        self.deal_damage(x, DamageTarget::Object(y), px, false);
                        self.deal_damage(y, DamageTarget::Object(x), py, false);
                    }
                }
            }
            Effect::Attach { what, to } => {
                let ts: Vec<ObjectId> = self
                    .objects_of(&to, r)
                    .into_iter()
                    .filter(|&o| self.obj(o).zone == Zone::Battlefield)
                    .collect();
                if let Some(&t) = ts.first() {
                    for w in self.objects_of(&what, r) {
                        if self.obj(w).zone != Zone::Battlefield || w == t {
                            continue;
                        }
                        let equip = self.face_of(w).type_line.has_sub("Equipment");
                        if equip && !self.is_creature(t) {
                            continue;
                        }
                        let ts2 = self.new_timestamp();
                        let o = self.obj_mut(w);
                        o.attached_to = Some(t);
                        o.timestamp = ts2;
                        self.bf_version += 1;
                        self.emit(EventKind::Attach {
                            attachment: w,
                            to: t,
                        });
                    }
                }
            }
            Effect::PutOnLibrary { what, top } => {
                for o in self.objects_of(&what, r) {
                    if self.obj(o).zone != Zone::Battlefield {
                        continue;
                    }
                    let owner = self.obj(o).owner;
                    let n = self.move_to(o, Zone::Library(owner), top);
                    if !top {
                        // move_to with `false` puts it on top too in some paths: ensure bottom.
                        let lib = &mut self.zones.library[owner as usize];
                        if let Some(pos) = lib.iter().position(|&c| c == n) {
                            let c = lib.remove(pos);
                            lib.push(c);
                        }
                    }
                }
            }
            Effect::DigUntil {
                filter,
                found_to,
                rest_to,
            } => {
                let p = r.controller;
                let mut revealed = vec![];
                let mut found = None;
                while let Some(&top) = self.zones.library[p as usize].first() {
                    if self.matches_base(&filter, p, Some(r.source), top) {
                        found = Some(top);
                        break;
                    }
                    let n = self.move_to(top, Zone::Exile, false);
                    revealed.push(n);
                }
                r.previous.clear();
                if let Some(c) = found {
                    let n = match found_to.as_str() {
                        "hand" => self.move_to(c, Zone::Hand(p), false),
                        "graveyard" => self.move_to(c, Zone::Graveyard(p), false),
                        _ => {
                            let n = self.move_to(c, Zone::Battlefield, false);
                            self.enter_battlefield(n, p);
                            self.on_enter(n);
                            n
                        }
                    };
                    r.previous.push(n);
                }
                for c in revealed {
                    match rest_to.as_str() {
                        "graveyard" => {
                            self.move_to(c, Zone::Graveyard(p), false);
                        }
                        "exile" => {}
                        _ => {
                            let n = self.move_to(c, Zone::Library(p), false);
                            let lib = &mut self.zones.library[p as usize];
                            if let Some(pos) = lib.iter().position(|&x| x == n) {
                                let x = lib.remove(pos);
                                lib.push(x);
                            }
                        }
                    }
                }
            }
            Effect::SacrificeObj { what } => {
                for o in self.objects_of(&what, r) {
                    if self.obj(o).zone == Zone::Battlefield
                        && self.obj(o).controller == r.controller
                    {
                        let owner = self.obj(o).owner;
                        self.move_to(o, Zone::Graveyard(owner), false);
                    }
                }
            }
            Effect::MoveChosen {
                zone,
                filter,
                n,
                to,
            } => {
                let p = r.controller;
                let src = self.try_obj(r.source).map(|_| r.source);
                let pool: Vec<ObjectId> = match zone.as_str() {
                    "hand" => self.zones.hand[p as usize].clone(),
                    _ => self.zones.graveyard[p as usize].clone(),
                };
                let mut cands: Vec<ObjectId> = pool
                    .into_iter()
                    .filter(|&c| self.matches_base(&filter, p, src, c))
                    .collect();
                cands.sort_by_key(|&c| {
                    (std::cmp::Reverse(self.face_of(c).mana_cost.mana_value()), c)
                });
                r.previous.clear();
                for c in cands.into_iter().take(n as usize) {
                    let nid = match to {
                        SearchDest::Hand => self.move_to(c, Zone::Hand(p), false),
                        SearchDest::LibraryTop => self.move_to(c, Zone::Library(p), true),
                        SearchDest::Battlefield { tapped } => {
                            let nid = self.move_to(c, Zone::Battlefield, false);
                            self.enter_battlefield(nid, p);
                            if tapped {
                                self.obj_mut(nid).tapped = true;
                            }
                            self.on_enter(nid);
                            nid
                        }
                    };
                    r.previous.push(nid);
                }
            }
            Effect::MoveAllFromGraveyard { who, filter, to } => {
                let src = self.try_obj(r.source).map(|_| r.source);
                r.previous.clear();
                for p in self.players_of(&who, r, bound) {
                    let cards: Vec<ObjectId> = self.zones.graveyard[p as usize]
                        .clone()
                        .into_iter()
                        .filter(|&c| self.matches_base(&filter, r.controller, src, c))
                        .collect();
                    for c in cards {
                        let owner = self.obj(c).owner;
                        let nid = match to.as_str() {
                            "battlefield" => {
                                let nid = self.move_to(c, Zone::Battlefield, false);
                                self.enter_battlefield(nid, r.controller);
                                self.on_enter(nid);
                                nid
                            }
                            "hand" => self.move_to(c, Zone::Hand(owner), false),
                            "library" => self.move_to(c, Zone::Library(owner), false),
                            _ => self.move_to(c, Zone::Exile, false),
                        };
                        r.previous.push(nid);
                    }
                    if to == "library" {
                        self.shuffle_library(p);
                    }
                }
            }
            Effect::ForEachPlayer { who, effects } => {
                let ps = self.players_of(&who, r, None);
                for p in ps.into_iter().rev() {
                    for e in effects.iter().rev() {
                        r.queue.push((e.clone(), Some(p)));
                    }
                }
            }
            Effect::PreventNext { target, n } => {
                let t = match r.targets.get(target as usize) {
                    Some(Target::Player(p)) => Some(DamageTarget::Player(*p)),
                    Some(Target::Object(o)) => Some(DamageTarget::Object(*o)),
                    _ => None,
                };
                if let Some(t) = t {
                    let turn = self.turn.number;
                    self.prevention.push((t, n as i32, turn));
                }
            }
            Effect::DamageFrom { from, to, n } => {
                let n = self.amount(&n, r);
                // A spell on the stack deals the damage itself ("it deals 7 damage to ...").
                let Some(src) = self.objects_of(&from, r).into_iter().next().or_else(|| {
                    (from == ObjRef::This && self.try_obj(r.source).is_some()).then_some(r.source)
                }) else {
                    return;
                };
                match to {
                    crate::script::DamageTo::Target(t) => {
                        match r.targets.get(t as usize).copied() {
                            Some(Target::Player(p)) => {
                                self.deal_damage(src, DamageTarget::Player(p), n, false)
                            }
                            Some(Target::Object(o))
                                if self
                                    .try_obj(o)
                                    .map(|x| x.zone == Zone::Battlefield)
                                    .unwrap_or(false) =>
                            {
                                self.deal_damage(src, DamageTarget::Object(o), n, false)
                            }
                            _ => {}
                        }
                    }
                    crate::script::DamageTo::Objects(what) => {
                        for o in self.objects_of(&what, r) {
                            if self.obj(o).zone == Zone::Battlefield {
                                self.deal_damage(src, DamageTarget::Object(o), n, false);
                            }
                        }
                    }
                    crate::script::DamageTo::Players(who) => {
                        for p in self.players_of(&who, r, bound) {
                            self.deal_damage(src, DamageTarget::Player(p), n, false);
                        }
                    }
                }
            }
            Effect::AtEndStep { what, exile } => {
                for o in self.objects_of(&what, r) {
                    self.at_end_step.push((o, exile));
                }
            }
            Effect::Kw(k) => self.exec_kw(k, r),
            Effect::Proliferate => {
                let me = r.controller;
                for id in self.zones.battlefield.clone() {
                    let mine = self.obj(id).controller == me;
                    let kinds: Vec<CounterKind> = self
                        .obj(id)
                        .counters
                        .iter()
                        .filter(|(k, v)| {
                            **v > 0
                                && ((mine && **k != CounterKind::MinusOne)
                                    || (!mine && **k == CounterKind::MinusOne))
                        })
                        .map(|(k, _)| *k)
                        .collect();
                    for k in kinds {
                        let n = self.modified_quantity(id, Some(k), 1);
                        *self.obj_mut(id).counters.entry(k).or_insert(0) += n;
                    }
                }
                for p in self.seats.clone() {
                    if p != me && self.player(p).poison > 0 {
                        self.player_mut(p).poison += 1;
                    }
                }
            }
            Effect::Regenerate { what } => {
                for o in self.objects_of(&what, r) {
                    if self.obj(o).zone == Zone::Battlefield {
                        self.obj_mut(o).regen_shields += 1;
                    }
                }
            }
            Effect::Destroy { what } => {
                let objs = self.objects_of(&what, r);
                // The permanents destroyed this way are remembered.
                r.previous.clear();
                for o in objs {
                    if !self.has_kw(o, Keyword::Indestructible) && !self.try_regenerate(o) {
                        let owner = self.obj(o).owner;
                        let n = self.move_to(o, Zone::Graveyard(owner), false);
                        r.previous.push(n);
                    }
                }
            }
            Effect::Exile { what } => {
                let objs = self.objects_of(&what, r);
                r.previous.clear();
                for o in objs {
                    let n = self.move_to(o, Zone::Exile, false);
                    r.previous.push(n);
                }
            }
            Effect::ReturnToBattlefield { what, tapped } => {
                let objs = self.objects_of(&what, r);
                r.previous.clear();
                for o in objs {
                    if self.obj(o).zone == Zone::Battlefield || self.obj(o).zone == Zone::Stack {
                        continue;
                    }
                    let owner = self.obj(o).owner;
                    let n = self.move_to(o, Zone::Battlefield, false);
                    self.enter_battlefield(n, owner);
                    if tapped {
                        self.obj_mut(n).tapped = true;
                    }
                    self.on_enter(n);
                    r.previous.push(n);
                }
            }
            Effect::Bounce { what } => {
                for o in self.objects_of(&what, r) {
                    let owner = self.obj(o).owner;
                    self.move_to(o, Zone::Hand(owner), false);
                }
            }
            Effect::Tap { what } => {
                for o in self.objects_of(&what, r) {
                    self.tap_permanent(o);
                }
            }
            Effect::Untap { what } => {
                for o in self.objects_of(&what, r) {
                    self.obj_mut(o).tapped = false;
                }
            }
            Effect::Sacrifice { who, filter, n } => {
                let n = self.amount(&n, r).max(0) as u32;
                if let Some(&p) = self.players_of(&who, r, bound).first() {
                    let opts: Vec<ObjectId> = self
                        .battlefield_of(p)
                        .filter(|&id| self.matches(&filter, p, Some(r.source), id))
                        .collect();
                    self.choose(
                        r,
                        p,
                        "sacrifice",
                        opts,
                        n,
                        n,
                        Awaiting::Sacrifice { player: p },
                    );
                }
            }
            Effect::GainProtection {
                what,
                color,
                chosen,
            } => {
                let c = if chosen {
                    self.try_obj(r.source).and_then(|o| o.chosen_color)
                } else if color.is_some() {
                    color
                } else {
                    // Most common color among opponents' permanents.
                    let me = r.controller;
                    let mut best = (0, None);
                    for col in mtg_cards::Color::ALL {
                        let n = self
                            .zones
                            .battlefield
                            .iter()
                            .filter(|&&b| {
                                self.obj(b).controller != me && self.chars(b).colors.contains(col)
                            })
                            .count();
                        if n > best.0 {
                            best = (n, Some(col));
                        }
                    }
                    best.1
                };
                if let Some(c) = c {
                    let mut ks = KeywordSet::default();
                    ks.insert(Keyword::protection_from(c));
                    for o in self.objects_of(&what, r) {
                        self.eot_pumps.push(EotPump {
                            object: o,
                            power: 0,
                            toughness: 0,
                            keywords: ks,
                        });
                    }
                }
            }
            Effect::TakeFromZone {
                who,
                from,
                filter,
                n,
                to,
                they_choose,
                linked,
            } => {
                let n = self.amount(&n, r).max(0) as usize;
                let me = r.controller;
                let host_here = self
                    .try_obj(r.source)
                    .map(|o| o.zone == Zone::Battlefield)
                    .unwrap_or(false);
                if linked && !host_here {
                    return;
                }
                r.previous.clear();
                for p in self.players_of(&who, r, bound) {
                    let zone: Vec<ObjectId> = match from.as_str() {
                        "hand" => self.hand(p).to_vec(),
                        "graveyard" => self.zones.graveyard[p as usize].clone(),
                        _ => self.library(p).to_vec(),
                    };
                    let mut cards: Vec<ObjectId> = zone
                        .into_iter()
                        .filter(|&c| self.matches(&filter, me, Some(r.source), c))
                        .collect();
                    cards.sort_by_key(|&c| self.face_of(c).mana_cost.mana_value());
                    if !they_choose {
                        cards.reverse();
                    }
                    for c in cards.into_iter().take(n) {
                        let dest = match to.as_str() {
                            "exile" => Zone::Exile,
                            "hand" => Zone::Hand(me),
                            "graveyard" => Zone::Graveyard(self.obj(c).owner),
                            "library" => Zone::Library(self.obj(c).owner),
                            _ => Zone::Battlefield,
                        };
                        let nid = self.move_to(c, dest, true);
                        if dest == Zone::Battlefield {
                            self.enter_battlefield(nid, me);
                            self.on_enter(nid);
                        }
                        if linked {
                            self.linked_exiles.push((r.source, nid));
                        }
                        r.previous.push(nid);
                    }
                    if from == "library" {
                        let mut lib = self.zones.library[p as usize].clone();
                        self.rng.shuffle(&format!("shuffle/p{p}"), &mut lib);
                        self.zones.library[p as usize] = lib;
                    }
                }
            }
            Effect::DiscardSelected {
                who,
                filter,
                n,
                rule,
            } => {
                let n = self.amount(&n, r).max(0) as usize;
                let me = r.controller;
                r.previous.clear();
                for p in self.players_of(&who, r, bound) {
                    let mut cards: Vec<ObjectId> = self
                        .hand(p)
                        .iter()
                        .copied()
                        .filter(|&c| self.matches(&filter, me, Some(r.source), c))
                        .collect();
                    let picked: Vec<ObjectId> = match rule.as_str() {
                        "all" => cards,
                        "random" => {
                            self.rng.shuffle("discard", &mut cards);
                            cards.into_iter().take(n).collect()
                        }
                        _ => {
                            cards.sort_by_key(|&c| {
                                std::cmp::Reverse(self.face_of(c).mana_cost.mana_value())
                            });
                            cards.into_iter().take(n).collect()
                        }
                    };
                    for c in picked {
                        let name = self.name(c);
                        let nid = self.move_to(c, Zone::Graveyard(p), false);
                        r.previous.push(nid);
                        self.emit(EventKind::Discard {
                            player: p,
                            card: c,
                            name,
                        });
                    }
                }
            }
            Effect::DamageDivided { first, count, n } => {
                let mut left = self.amount(&n, r).max(0);
                let mut ts: Vec<Target> = (first..first.saturating_add(count))
                    .filter_map(|i| r.targets.get(i as usize).copied())
                    .filter(|t| match t {
                        Target::Object(o) => self
                            .try_obj(*o)
                            .map(|x| x.zone == Zone::Battlefield)
                            .unwrap_or(false),
                        Target::Player(p) => !self.player(*p).lost,
                        _ => false,
                    })
                    .collect();
                // Creatures first, players last.
                ts.sort_by_key(|t| matches!(t, Target::Player(_)));
                let k = ts.len();
                for (i, t) in ts.into_iter().enumerate() {
                    if left <= 0 {
                        break;
                    }
                    let must_leave = (k - i - 1) as i32;
                    let give = if i + 1 == k {
                        left
                    } else {
                        let lethal = match t {
                            Target::Object(o) => {
                                (self.chars(o).toughness - self.obj(o).damage).max(1)
                            }
                            _ => left,
                        };
                        lethal.min(left - must_leave).max(1)
                    };
                    left -= give;
                    let dt = match t {
                        Target::Object(o) => DamageTarget::Object(o),
                        Target::Player(p) => DamageTarget::Player(p),
                        _ => continue,
                    };
                    let src = r.source;
                    self.deal_damage(src, dt, give, false);
                }
            }
            Effect::ChooseForSource { what } => {
                let (t, c) = self.prominent_type_and_color(r.controller);
                if let Some(o) = self.objects.get_mut(&r.source) {
                    if what == "type" {
                        o.chosen_type = t;
                    } else {
                        o.chosen_color = c;
                    }
                }
            }
            Effect::FlipCoin { win, lose } => {
                use rand::Rng;
                let won = self.rng.stream("coin").gen_bool(0.5);
                let source_name = self.defs[r.def as usize].name.clone();
                self.emit(EventKind::EffectApplied {
                    source_name,
                    effect: format!("coin flip: {}", if won { "won" } else { "lost" }),
                });
                for e in (if won { win } else { lose }).into_iter().rev() {
                    r.queue.push((e, bound));
                }
            }
            Effect::SetDay(d) => self.dn_set(d),
            Effect::Saddle { what } => {
                let t = self.turn.number;
                for o in self.objects_of(&what, r) {
                    self.obj_mut(o).saddled_turn = t;
                }
            }
            Effect::RollDice { sides, results } => {
                use rand::Rng;
                let n = self.rng.stream("dice").gen_range(1..=sides.max(1)) as i32;
                r.roll = n;
                let source_name = self.defs[r.def as usize].name.clone();
                self.emit(EventKind::EffectApplied {
                    source_name,
                    effect: format!("rolled {n} on a d{sides}"),
                });
                for (lo, hi, effs) in results {
                    if lo <= n && n <= hi {
                        for e in effs.into_iter().rev() {
                            r.queue.push((e, bound));
                        }
                    }
                }
            }
            Effect::Monstrosity { n } => {
                let n = self.amount(&n, r).max(0);
                let here = self
                    .try_obj(r.source)
                    .map(|o| o.zone == Zone::Battlefield && !o.monstrous)
                    .unwrap_or(false);
                if here {
                    let k = self.modified_quantity(r.source, Some(CounterKind::PlusOne), n);
                    *self
                        .obj_mut(r.source)
                        .counters
                        .entry(CounterKind::PlusOne)
                        .or_insert(0) += k;
                    self.obj_mut(r.source).monstrous = true;
                    let src = r.source;
                    self.scan_triggers(|_, s, ev| {
                        matches!(ev, TriggerEvent::MonstrousSelf) && s == src
                    });
                }
            }
            Effect::Echo { cost } => {
                let here = self
                    .try_obj(r.source)
                    .map(|o| o.zone == Zone::Battlefield && !o.echo_done)
                    .unwrap_or(false);
                if here {
                    self.obj_mut(r.source).echo_done = true;
                    r.queue.push((
                        Effect::Unless {
                            payer: PlayerRef::You,
                            cost,
                            effects: vec![Effect::SacrificeObj { what: ObjRef::This }],
                        },
                        None,
                    ));
                }
            }
            Effect::LoseKeywords { what, keywords } => {
                let mut ks = KeywordSet::default();
                for k in keywords {
                    ks.insert(k);
                }
                for o in self.objects_of(&what, r) {
                    self.eot_debuffs.push((o, ks));
                }
            }
            Effect::SkipNextUntap { what } => {
                for o in self.objects_of(&what, r) {
                    self.obj_mut(o).skip_next_untap = true;
                }
            }
            Effect::RevealFromHand {
                who,
                filter,
                n,
                rule,
            } => {
                let n = self.amount(&n, r).max(0) as usize;
                let me = r.controller;
                r.previous.clear();
                for p in self.players_of(&who, r, bound) {
                    let mut cards: Vec<ObjectId> = self
                        .hand(p)
                        .iter()
                        .copied()
                        .filter(|&c| self.matches(&filter, me, Some(r.source), c))
                        .collect();
                    match rule.as_str() {
                        "all" => {}
                        "random" => {
                            self.rng.shuffle("reveal", &mut cards);
                            cards.truncate(n);
                        }
                        _ => {
                            cards.sort_by_key(|&c| {
                                std::cmp::Reverse(self.face_of(c).mana_cost.mana_value())
                            });
                            cards.truncate(n);
                        }
                    }
                    r.previous.extend(cards);
                }
            }
            Effect::RevealHand { who } => {
                r.previous = self
                    .players_of(&who, r, bound)
                    .into_iter()
                    .flat_map(|p| self.hand(p).to_vec())
                    .collect();
            }
            Effect::Amass { token, n } => {
                let n = self.amount(&n, r).max(0);
                let me = r.controller;
                let army = self
                    .battlefield_of(me)
                    .find(|&id| self.chars(id).types.has_sub("Army"));
                let army = match army {
                    Some(a) => Some(a),
                    None => self.create_token(&token, me, false),
                };
                if let Some(a) = army {
                    let k = self.modified_quantity(a, Some(CounterKind::PlusOne), n);
                    *self
                        .obj_mut(a)
                        .counters
                        .entry(CounterKind::PlusOne)
                        .or_insert(0) += k;
                    r.previous = vec![a];
                }
            }
            Effect::ExileLinked { what } => {
                // 610.3c: if the source already left the battlefield, nothing is exiled.
                let host_here = self
                    .try_obj(r.source)
                    .map(|o| o.zone == Zone::Battlefield)
                    .unwrap_or(false);
                if host_here {
                    r.previous.clear();
                    for o in self.objects_of(&what, r) {
                        let n = self.move_to(o, Zone::Exile, false);
                        self.linked_exiles.push((r.source, n));
                        r.previous.push(n);
                    }
                }
            }
            Effect::PeekTop { n, filter } => {
                let n = self.amount(&n, r).clamp(0, 60) as usize;
                let me = r.controller;
                r.previous = self
                    .library(me)
                    .iter()
                    .take(n)
                    .copied()
                    .filter(|&c| {
                        filter
                            .as_ref()
                            .map(|f| self.matches(f, me, Some(r.source), c))
                            .unwrap_or(true)
                    })
                    .collect();
            }
            Effect::PlayerCounters { who, counter, n } => {
                let n = self.amount(&n, r).max(0) as u32;
                for p in self.players_of(&who, r, bound) {
                    *self
                        .player_mut(p)
                        .counters
                        .entry(counter.clone())
                        .or_insert(0) += n;
                }
            }
            Effect::UntapUpTo { filter, n } => {
                let n = self.amount(&n, r).clamp(0, 30) as usize;
                let me = r.controller;
                let mut cands: Vec<ObjectId> = self
                    .battlefield_of(me)
                    .filter(|&id| {
                        self.obj(id).tapped && self.matches(&filter, me, Some(r.source), id)
                    })
                    .collect();
                // Fixed rule: the permanents with the most mana abilities first.
                cands.sort_by_key(|&id| std::cmp::Reverse(self.face_of(id).mana_abilities.len()));
                for id in cands.into_iter().take(n) {
                    self.obj_mut(id).tapped = false;
                }
            }
            Effect::CopySpell { what, n } => {
                let n = self.amount(&n, r).clamp(0, 20);
                for o in self.objects_of(&what, r) {
                    let src = self.obj(o).clone();
                    if src.zone != Zone::Stack {
                        continue;
                    }
                    for _ in 0..n {
                        let id = self.create_object(src.def, r.controller, Zone::Stack);
                        {
                            let c = self.obj_mut(id);
                            c.is_token = true;
                            c.face = src.face;
                            c.x = src.x;
                            c.targets = src.targets.clone();
                            c.mode = src.mode;
                            c.alt = src.alt;
                            c.kicked = src.kicked;
                            c.controller = r.controller;
                        }
                        self.zones.stack.push(StackItem::Spell(id));
                        let name = self.name(id);
                        self.emit(EventKind::TokenCreated {
                            token: id,
                            name,
                            player: r.controller,
                        });
                    }
                }
            }
            Effect::CounterSpell {
                target,
                unless,
                exile,
            } => {
                if let Some(Target::Object(o)) = r.targets.get(target as usize).copied() {
                    if self
                        .try_obj(o)
                        .map(|x| self.face_of(x.id).cant_be_countered)
                        .unwrap_or(false)
                    {
                        return; // "This spell can't be countered."
                    }
                    if let (Some(cost), Some(spell)) = (&unless, self.try_obj(o)) {
                        let ctrl = spell.controller;
                        if let Some(pay) = self.find_payment(ctrl, cost) {
                            self.pay(ctrl, &pay);
                            return; // paid: not countered
                        }
                    }
                    if self
                        .try_obj(o)
                        .map(|x| x.zone == Zone::Stack)
                        .unwrap_or(false)
                    {
                        let z = if exile {
                            Zone::Exile
                        } else {
                            self.spell_exit_zone(o)
                        };
                        self.move_to(o, z, false);
                    }
                }
            }
            Effect::CreateToken {
                token,
                n,
                tapped,
                pt,
            } => {
                let n = self.amount(&n, r).max(0);
                let pt = pt.map(|(a, b)| (self.amount(&a, r), self.amount(&b, r)));
                self.token_pt_ctx = pt;
                r.previous.clear();
                let mut total = n;
                let mut i = 0;
                while i < total.min(500) {
                    let Some(id) = self.create_token(&token, r.controller, tapped) else {
                        break;
                    };
                    if i == 0 {
                        // Token doublers: the first token shows which replacements apply.
                        total = self.modified_quantity(id, None, n);
                    }
                    r.previous.push(id);
                    i += 1;
                }
                self.token_pt_ctx = None;
            }
            Effect::Search { filter, n, to, who } => {
                let Some(&p) = self.players_of(&who, r, bound).first() else {
                    return;
                };
                if self.player(p).kind != PlayerKind::Active {
                    return;
                }
                let opts: Vec<ObjectId> = self
                    .library(p)
                    .iter()
                    .copied()
                    .filter(|&id| self.matches(&filter, p, None, id))
                    .collect();
                self.choose(
                    r,
                    p,
                    "search",
                    opts,
                    0,
                    n,
                    Awaiting::Search { to, player: p },
                );
            }
            Effect::PutLandFromHand { tapped } => {
                let p = r.controller;
                let opts: Vec<ObjectId> = self
                    .hand(p)
                    .iter()
                    .copied()
                    .filter(|&id| self.face_of(id).type_line.has(CardType::Land))
                    .collect();
                self.choose(
                    r,
                    p,
                    "put a land onto the battlefield",
                    opts,
                    0,
                    1,
                    Awaiting::LandFromHand { player: p, tapped },
                );
            }
            Effect::Scry { n } | Effect::Surveil { n } => {
                let p = r.controller;
                let cards: Vec<ObjectId> =
                    self.library(p).iter().copied().take(n as usize).collect();
                let scry = matches!(e, Effect::Scry { .. });
                let aw = if scry {
                    Awaiting::Scry {
                        player: p,
                        cards: cards.clone(),
                    }
                } else {
                    Awaiting::Surveil {
                        player: p,
                        cards: cards.clone(),
                    }
                };
                self.choose(
                    r,
                    p,
                    if scry {
                        "scry: pick cards to put on the bottom"
                    } else {
                        "surveil: pick cards to put into the graveyard"
                    },
                    cards,
                    0,
                    n,
                    aw,
                );
            }
            Effect::Mill { who, n } => {
                let n = self.amount(&n, r).max(0) as usize;
                for p in self.players_of(&who, r, bound) {
                    let top: Vec<ObjectId> = self.library(p).iter().copied().take(n).collect();
                    for c in top {
                        self.move_to(c, Zone::Graveyard(p), false);
                    }
                }
            }
            Effect::AddCounters { what, kind, n } => {
                let n = self.amount(&n, r);
                for o in self.objects_of(&what, r) {
                    let n = self.modified_quantity(o, Some(kind), n);
                    let e = self.obj_mut(o).counters.entry(kind).or_insert(0);
                    *e = (*e + n).max(0);
                }
            }
            Effect::Pump {
                what,
                power,
                toughness,
                keywords,
            } => {
                let mut ks = KeywordSet::default();
                for k in keywords {
                    ks.insert(k);
                }
                for o in self.objects_of(&what, r) {
                    self.eot_pumps.push(EotPump {
                        object: o,
                        power,
                        toughness,
                        keywords: ks,
                    });
                }
            }
            Effect::BecomeCopy {
                what,
                of,
                until_eot,
                mods,
            } => {
                let Some(&src) = self.objects_of(&of, r).first() else {
                    return;
                };
                let (d, f) = (self.obj(src).def, self.obj(src).face);
                for o in self.objects_of(&what, r) {
                    if self.obj(o).zone != Zone::Battlefield || o == src {
                        continue;
                    }
                    let (od, of_) = (self.obj(o).def, self.obj(o).face);
                    if until_eot && !self.eot_copies.iter().any(|e| e.0 == o) {
                        self.eot_copies.push((o, od, of_));
                    }
                    let ob = self.obj_mut(o);
                    if ob.printed_def.is_none() {
                        ob.printed_def = Some((od, of_));
                    }
                    ob.def = d;
                    ob.face = f;
                    ob.copy_mods = mods.clone().map(Box::new);
                    if mods.as_ref().map(|m| m.nonlegendary).unwrap_or(false) {
                        ob.nonlegendary = true;
                    }
                    self.bf_version += 1;
                }
            }
            Effect::Animate {
                what,
                power,
                toughness,
                types,
                subtypes,
                replace_subtypes,
                keywords,
                colors,
                until_eot,
            } => {
                let mut ks = KeywordSet::default();
                for k in keywords {
                    ks.insert(k);
                }
                for o in self.objects_of(&what, r) {
                    if self.obj(o).zone != Zone::Battlefield {
                        continue;
                    }
                    self.animations.push(crate::state::Animation {
                        object: o,
                        until_eot,
                        power,
                        toughness,
                        types: types.clone(),
                        subtypes: subtypes.clone(),
                        replace_subtypes,
                        keywords: ks,
                        colors,
                    });
                }
                self.bf_version += 1;
            }
            Effect::PumpBy {
                what,
                power,
                toughness,
                negate,
                keywords,
            } => {
                let mut ks = KeywordSet::default();
                for k in keywords {
                    ks.insert(k);
                }
                let mut pw = self.amount(&power, r);
                let mut tg = self.amount(&toughness, r);
                if negate.0 {
                    pw = -pw;
                }
                if negate.1 {
                    tg = -tg;
                }
                for o in self.objects_of(&what, r) {
                    self.eot_pumps.push(EotPump {
                        object: o,
                        power: pw,
                        toughness: tg,
                        keywords: ks,
                    });
                }
            }
            Effect::AddMana { produce, any_color } => {
                let p = r.controller;
                for t in produce {
                    self.player_mut(p).pool.add(t, false);
                }
                // Approximation: "any color" mana is the first color of the commander identity.
                let c = self
                    .player(p)
                    .commander_identity
                    .iter()
                    .next()
                    .map(crate::mana::ManaType::from_color)
                    .unwrap_or(crate::mana::ManaType::C);
                for _ in 0..any_color {
                    self.player_mut(p).pool.add(c, false);
                }
            }
            Effect::AddManaN {
                per,
                n,
                set,
                chosen,
            } => {
                let p = r.controller;
                let n = self.amount(&n, r).clamp(0, 200);
                let units: Vec<crate::mana::ManaType> = if chosen {
                    match self.try_obj(r.source).and_then(|o| o.chosen_color) {
                        Some(c) => vec![crate::mana::ManaType::from_color(c)],
                        None => vec![],
                    }
                } else if let Some(s) = set {
                    // Fixed rule: a commander color in the set, else the first type in it.
                    let pick = self
                        .player(p)
                        .commander_identity
                        .iter()
                        .map(crate::mana::ManaType::from_color)
                        .find(|t| s.contains(*t))
                        .or_else(|| s.iter().next());
                    pick.into_iter().collect()
                } else {
                    per
                };
                for _ in 0..n {
                    for &t in &units {
                        self.player_mut(p).pool.add(t, false);
                    }
                }
            }
            Effect::ExtraLandPlays { n } => {
                let p = r.controller;
                self.player_mut(p).land_plays_allowed += n;
            }
            Effect::ReturnFromGraveyard { target, to } => {
                if let Some(Target::Object(o)) = r.targets.get(target as usize).copied() {
                    if self
                        .try_obj(o)
                        .map(|x| matches!(x.zone, Zone::Graveyard(_)))
                        .unwrap_or(false)
                    {
                        let owner = self.obj(o).owner;
                        match to {
                            SearchDest::Hand => {
                                self.move_to(o, Zone::Hand(owner), false);
                            }
                            SearchDest::LibraryTop => {
                                self.move_to(o, Zone::Library(owner), true);
                            }
                            _ => {
                                let new = self.move_to(o, Zone::Battlefield, false);
                                self.enter_battlefield(new, r.controller);
                                self.on_enter(new);
                                r.previous = vec![new];
                            }
                        }
                    }
                }
            }
            Effect::PutFromHandOnTop { n } => {
                let p = r.controller;
                let hand = self.hand(p).to_vec();
                self.choose(
                    r,
                    p,
                    "put cards from hand on top of library",
                    hand,
                    n,
                    n,
                    Awaiting::PutOnTop { player: p },
                );
            }
            Effect::Dig {
                n,
                take,
                filter,
                rest_to_graveyard,
                to_battlefield,
                mandatory,
            } => {
                let p = r.controller;
                let cards: Vec<ObjectId> =
                    self.library(p).iter().copied().take(n as usize).collect();
                let opts: Vec<ObjectId> = cards
                    .iter()
                    .copied()
                    .filter(|&c| self.matches(&filter, p, None, c))
                    .collect();
                self.choose(
                    r,
                    p,
                    "dig: pick cards to put into your hand",
                    opts.clone(),
                    if mandatory {
                        take.min(opts.len() as u32)
                    } else {
                        0
                    },
                    take,
                    Awaiting::Dig {
                        player: p,
                        cards,
                        rest_to_graveyard,
                        to_battlefield,
                    },
                );
            }
            Effect::ReturnChosen { filter, n } => {
                let p = r.controller;
                let opts: Vec<ObjectId> = self
                    .battlefield_of(p)
                    .filter(|&id| self.matches(&filter, p, Some(r.source), id))
                    .collect();
                self.choose(
                    r,
                    p,
                    "return to hand",
                    opts,
                    n,
                    n,
                    Awaiting::ReturnToHand { player: p },
                );
            }
            Effect::DigEx {
                who,
                n,
                take,
                all,
                filter,
                optional,
                to,
                tapped,
                rest,
                random_order,
            } => {
                let n = self.amount(&n, r).max(0) as usize;
                let me = r.controller;
                let players = self.players_of(&who, r, bound);
                r.previous.clear();
                if all || players.len() != 1 {
                    for p in players {
                        let cards: Vec<ObjectId> =
                            self.library(p).iter().copied().take(n).collect();
                        let picked: Vec<ObjectId> = cards
                            .iter()
                            .copied()
                            .filter(|&c| all && self.matches(&filter, me, Some(r.source), c))
                            .collect();
                        self.dig_finish(r, cards, picked, &to, tapped, &rest, random_order);
                    }
                    return;
                }
                let p = players[0];
                let cards: Vec<ObjectId> = self.library(p).iter().copied().take(n).collect();
                let opts: Vec<ObjectId> = cards
                    .iter()
                    .copied()
                    .filter(|&c| self.matches(&filter, me, Some(r.source), c))
                    .collect();
                let max = match &take {
                    Some(a) => self.amount(a, r).max(0) as u32,
                    None => opts.len() as u32,
                };
                let min = if optional || take.is_none() {
                    0
                } else {
                    max.min(opts.len() as u32)
                };
                let purpose = match to.as_str() {
                    "hand" => "dig: pick cards to put into your hand".to_string(),
                    "battlefield" => "dig: pick cards to put onto the battlefield".to_string(),
                    t if t.starts_with("library") && rest == "graveyard" => {
                        "dig: pick cards to keep in the library".to_string()
                    }
                    "library:-1" => "put on the bottom of the library".to_string(),
                    t => format!("dig: pick cards to move to {t}"),
                };
                self.choose(
                    r,
                    me,
                    &purpose,
                    opts,
                    min,
                    max,
                    Awaiting::DigEx {
                        cards,
                        to,
                        tapped,
                        rest,
                        random_order,
                    },
                );
            }
            Effect::SearchEx {
                who,
                filter,
                n,
                to,
                tapped,
                mandatory,
                also,
            } => {
                let Some(&p) = self.players_of(&who, r, bound).first() else {
                    return;
                };
                if self.player(p).kind != PlayerKind::Active {
                    return;
                }
                let mut pool: Vec<ObjectId> = self.library(p).to_vec();
                for z in &also {
                    match z.as_str() {
                        "graveyard" => pool.extend(self.zones.graveyard[p as usize].iter()),
                        "hand" => pool.extend(self.zones.hand[p as usize].iter()),
                        _ => {}
                    }
                }
                let opts: Vec<ObjectId> = pool
                    .into_iter()
                    .filter(|&id| self.matches(&filter, p, Some(r.source), id))
                    .collect();
                let max = match &n {
                    Some(a) => self.amount(a, r).max(0) as u32,
                    None => opts.len() as u32,
                };
                let purpose = if to == "graveyard" || to == "exile" {
                    format!("search: put cards into {to}")
                } else {
                    "search".to_string()
                };
                self.choose(
                    r,
                    p,
                    &purpose,
                    opts.clone(),
                    if mandatory {
                        max.min(opts.len() as u32)
                    } else {
                        0
                    },
                    max,
                    Awaiting::SearchEx {
                        player: p,
                        to,
                        tapped,
                    },
                );
            }
            Effect::CastFromEffect {
                what,
                zone,
                filter,
                n,
                optional,
                free,
                exile_after,
            } => {
                let me = r.controller;
                let mut cards: Vec<ObjectId> = match &what {
                    Some(w) => self.objects_of(w, r),
                    None => {
                        let mut v = vec![];
                        for p in self.seats.clone() {
                            match zone.as_str() {
                                "hand" => v.extend(self.zones.hand[p as usize].iter().copied()),
                                "graveyard" => {
                                    v.extend(self.zones.graveyard[p as usize].iter().copied())
                                }
                                _ => {}
                            }
                        }
                        if zone == "exile" {
                            v.extend(self.zones.exile.iter().copied());
                        }
                        v
                    }
                };
                let src = self.try_obj(r.source).map(|_| r.source);
                cards.retain(|&c| {
                    !matches!(self.obj(c).zone, Zone::Battlefield | Zone::Stack)
                        && self.matches_base(&filter, me, src, c)
                });
                let remaining = match &n {
                    Some(a) => self.amount(a, r).max(0) as u32,
                    None => cards.len() as u32,
                };
                self.offer_effect_cast(r, cards, remaining, optional, exile_after, free);
            }
            Effect::MoveTo { what, to, tapped } => {
                let objs = self.objects_of(&what, r);
                r.previous.clear();
                let mut shuffle = vec![];
                for o in objs {
                    let owner = self.obj(o).owner;
                    if to.starts_with("battlefield")
                        && matches!(self.obj(o).zone, Zone::Battlefield | Zone::Stack)
                    {
                        continue;
                    }
                    let n = if to == "library_shuffle" {
                        if !shuffle.contains(&owner) {
                            shuffle.push(owner);
                        }
                        self.move_to(o, Zone::Library(owner), true)
                    } else if to == "battlefield_you" {
                        if self.obj(o).zone == Zone::Battlefield {
                            continue;
                        }
                        self.put_card(o, "battlefield", r.controller, tapped)
                    } else {
                        self.put_card(o, &to, owner, tapped)
                    };
                    r.previous.push(n);
                }
                for p in shuffle {
                    self.shuffle_library(p);
                }
            }
            Effect::ExileGraveyard { who } => {
                for p in self.players_of(&who, r, bound) {
                    for c in self.zones.graveyard[p as usize].clone() {
                        self.move_to(c, Zone::Exile, false);
                    }
                }
            }
            Effect::AddNamedCounters { what, counter, n } => {
                let n = self.amount(&n, r);
                let kind = CounterKind::named(&counter);
                for o in self.objects_of(&what, r) {
                    let n = self.modified_quantity(o, Some(kind), n);
                    *self.obj_mut(o).counters.entry(kind).or_insert(0) += n;
                }
            }
            Effect::Unless {
                payer,
                cost,
                effects,
            } => {
                let payer = self.players_of(&payer, r, bound).first().copied();
                match payer {
                    Some(p)
                        if self.player(p).kind == PlayerKind::Active
                            && self.find_payment(p, &cost).is_some() =>
                    {
                        let prompt = format!(
                            "pay {cost} to prevent: {}",
                            effects.iter().map(describe).collect::<Vec<_>>().join(", ")
                        );
                        r.awaiting = Some(Awaiting::Unless {
                            payer: p,
                            cost,
                            effects,
                            bound,
                        });
                        self.pending = Pending::YesNo { player: p, prompt };
                    }
                    _ => {
                        for e in effects.into_iter().rev() {
                            r.queue.push((e, bound));
                        }
                    }
                }
            }
            Effect::UnlessX {
                payer,
                cost,
                effects,
                pay_then,
            } => {
                let payer = self.players_of(&payer, r, bound).first().copied();
                let mut mana = cost
                    .mana
                    .clone()
                    .unwrap_or_else(|| mtg_cards::ManaCost::generic(0));
                if let Some(g) = &cost.generic {
                    mana = mana.plus_generic(self.amount(g, r).max(0) as u32);
                }
                let can = payer
                    .map(|p| {
                        self.player(p).kind == PlayerKind::Active
                            && self.costx_payable(p, &mana, &cost)
                    })
                    .unwrap_or(false);
                if can {
                    let p = payer.unwrap();
                    let prompt = format!(
                        "pay {mana} {} to {}: {}",
                        costx_text(&cost),
                        if pay_then { "do" } else { "prevent" },
                        effects.iter().map(describe).collect::<Vec<_>>().join(", ")
                    );
                    r.awaiting = Some(Awaiting::UnlessX {
                        payer: p,
                        mana,
                        cost,
                        effects,
                        pay_then,
                        bound,
                    });
                    self.pending = Pending::YesNo { player: p, prompt };
                } else if !pay_then {
                    for e in effects.into_iter().rev() {
                        r.queue.push((e, bound));
                    }
                }
            }
            Effect::PayThen { cost, effects } => {
                let p = r.controller;
                if self.player(p).kind == PlayerKind::Active
                    && self.find_payment(p, &cost).is_some()
                {
                    let prompt = format!(
                        "pay {cost} to: {}",
                        effects.iter().map(describe).collect::<Vec<_>>().join(", ")
                    );
                    r.awaiting = Some(Awaiting::PayThen {
                        payer: p,
                        cost,
                        effects,
                    });
                    self.pending = Pending::YesNo { player: p, prompt };
                }
            }
            Effect::May { effects } => {
                r.awaiting = Some(Awaiting::May { effects });
                self.pending = Pending::YesNo {
                    player: r.controller,
                    prompt: "optional effect".into(),
                };
            }
        }
    }

    /// Apply a finished `Pending::Choose` to the current resolution.
    pub(crate) fn finish_choice(&mut self, picked: Vec<ObjectId>) {
        let Some(mut r) = self.resolving.take() else {
            return;
        };
        let aw = r.awaiting.take();
        match aw {
            Some(Awaiting::Search { to, player }) => {
                r.previous.clear();
                for c in picked {
                    match to {
                        SearchDest::Hand => {
                            let n = self.move_to(c, Zone::Hand(player), false);
                            r.previous.push(n);
                        }
                        SearchDest::Battlefield { tapped } => {
                            let n = self.move_to(c, Zone::Battlefield, false);
                            self.enter_battlefield(n, player);
                            if tapped {
                                self.obj_mut(n).tapped = true;
                            }
                            self.on_enter(n);
                            r.previous.push(n);
                        }
                        SearchDest::LibraryTop => {
                            let n = self.move_to(c, Zone::Library(player), true);
                            r.previous.push(n);
                        }
                    }
                }
                if to != SearchDest::LibraryTop {
                    self.shuffle_library(player);
                } else {
                    // Shuffle the rest, keep the found card on top.
                    let top = r.previous.first().copied();
                    let mut lib = self.zones.library[player as usize].clone();
                    lib.retain(|x| Some(*x) != top);
                    self.rng.shuffle(&format!("shuffle/p{player}"), &mut lib);
                    if let Some(t) = top {
                        lib.insert(0, t);
                    }
                    self.zones.library[player as usize] = lib;
                }
            }
            Some(Awaiting::Discard { player }) => {
                for c in picked {
                    let name = self.name(c);
                    let n = self.move_to(c, Zone::Graveyard(player), false);
                    r.previous.push(n);
                    self.emit(EventKind::Discard {
                        player,
                        card: c,
                        name,
                    });
                }
            }
            Some(Awaiting::Sacrifice { player }) => {
                for c in picked {
                    let n = self.move_to(c, Zone::Graveyard(player), false);
                    r.previous.push(n);
                }
            }
            Some(Awaiting::PutOnTop { player }) => {
                for c in picked {
                    self.move_to(c, Zone::Library(player), true);
                }
            }
            Some(Awaiting::Scry { player, cards }) => {
                for c in cards.iter().filter(|c| picked.contains(c)) {
                    let lib = &mut self.zones.library[player as usize];
                    lib.retain(|x| x != c);
                    lib.push(*c);
                }
            }
            Some(Awaiting::Surveil { player, cards }) => {
                for c in cards.iter().filter(|c| picked.contains(c)) {
                    self.move_to(*c, Zone::Graveyard(player), false);
                }
            }
            Some(Awaiting::LandFromHand { player, tapped }) => {
                for c in picked {
                    let n = self.move_to(c, Zone::Battlefield, false);
                    self.enter_battlefield(n, player);
                    if tapped {
                        self.obj_mut(n).tapped = true;
                    }
                    self.on_enter(n);
                }
            }
            Some(Awaiting::Dig {
                player,
                cards,
                rest_to_graveyard,
                to_battlefield,
            }) => {
                r.previous.clear();
                for c in &cards {
                    if picked.contains(c) && to_battlefield {
                        let n = self.move_to(*c, Zone::Battlefield, false);
                        self.enter_battlefield(n, player);
                        self.on_enter(n);
                        r.previous.push(n);
                    } else if picked.contains(c) {
                        let n = self.move_to(*c, Zone::Hand(player), false);
                        r.previous.push(n);
                    } else if rest_to_graveyard {
                        self.move_to(*c, Zone::Graveyard(player), false);
                    } else {
                        let lib = &mut self.zones.library[player as usize];
                        lib.retain(|x| x != c);
                        lib.push(*c);
                    }
                }
            }
            Some(Awaiting::ReturnToHand { player }) => {
                for c in picked {
                    let owner = self.obj(c).owner;
                    let _ = player;
                    self.move_to(c, Zone::Hand(owner), false);
                }
            }
            Some(Awaiting::ChooseCards { remember, .. }) => {
                self.add_chosen(&mut r, picked, remember);
            }
            Some(Awaiting::DigEx {
                cards,
                to,
                tapped,
                rest,
                random_order,
            }) => {
                r.previous.clear();
                self.dig_finish(&mut r, cards, picked, &to, tapped, &rest, random_order);
            }
            Some(Awaiting::SearchEx { player, to, tapped }) => {
                r.previous.clear();
                if to.starts_with("library") {
                    // Shuffle, then put the found cards on top (or at the bottom).
                    self.shuffle_library(player);
                    for c in picked.into_iter().rev() {
                        let n = self.put_card(c, &to, player, tapped);
                        r.previous.insert(0, n);
                    }
                } else {
                    for c in picked {
                        let n = self.put_card(c, &to, player, tapped);
                        r.previous.push(n);
                    }
                    self.shuffle_library(player);
                }
            }
            Some(Awaiting::ChooseOne { .. })
            | Some(Awaiting::TwoPiles { .. })
            | Some(Awaiting::May { .. })
            | Some(Awaiting::CastFree { .. })
            | Some(Awaiting::Unless { .. })
            | Some(Awaiting::PayThen { .. })
            | Some(Awaiting::UnlessX { .. })
            | None => {}
        }
        self.resolving = Some(r);
    }

    /// Add cards to the resolving source's chosen cards (and its "previous" objects).
    fn add_chosen(&mut self, r: &mut Resolution, picked: Vec<ObjectId>, remember: bool) {
        let v = self.chosen_cards.entry(r.source).or_default();
        for c in &picked {
            if !v.contains(c) {
                v.push(*c);
            }
        }
        if remember {
            for c in picked {
                if !r.previous.contains(&c) {
                    r.previous.push(c);
                }
            }
        }
    }

    /// A "choose one" option "pay {cost}: ..." is unavailable when the cost can't be paid
    /// ("... unless pays" options stay available: the effect happens if not paid).
    fn option_available(&self, effs: &[Effect], r: &Resolution) -> bool {
        match effs.first() {
            Some(Effect::PayThen { cost, .. }) => self.find_payment(r.controller, cost).is_some(),
            _ => true,
        }
    }

    pub(crate) fn answer_may(&mut self, yes: bool) {
        let Some(mut r) = self.resolving.take() else {
            return;
        };
        match r.awaiting.take() {
            Some(Awaiting::May { effects }) => {
                if yes {
                    for e in effects.into_iter().rev() {
                        r.queue.push((e, None));
                    }
                }
            }
            Some(Awaiting::Unless {
                payer,
                cost,
                effects,
                bound,
            }) => {
                let paid = yes
                    && match self.find_payment(payer, &cost) {
                        Some(pay) => {
                            self.pay(payer, &pay);
                            true
                        }
                        None => false,
                    };
                if !paid {
                    for e in effects.into_iter().rev() {
                        r.queue.push((e, bound));
                    }
                }
            }
            Some(Awaiting::UnlessX {
                payer,
                mana,
                cost,
                effects,
                pay_then,
                bound,
            }) => {
                let paid = yes && self.costx_payable(payer, &mana, &cost) && {
                    self.pay_costx(payer, &mana, &cost);
                    true
                };
                if paid == pay_then {
                    for e in effects.into_iter().rev() {
                        r.queue.push((e, bound));
                    }
                }
            }
            Some(Awaiting::PayThen {
                payer,
                cost,
                effects,
            }) => {
                if yes {
                    if let Some(pay) = self.find_payment(payer, &cost) {
                        self.pay(payer, &pay);
                        for e in effects.into_iter().rev() {
                            r.queue.push((e, None));
                        }
                    }
                }
            }
            Some(Awaiting::TwoPiles {
                a,
                b,
                chosen,
                unchosen,
                bound,
            }) => {
                let (c, u) = if yes { (a, b) } else { (b, a) };
                push_piles(&mut r, c, u, chosen, unchosen, bound);
            }
            Some(Awaiting::ChooseOne {
                player,
                bound,
                mut options,
            }) => {
                if yes || options.len() <= 1 {
                    if !options.is_empty() {
                        for e in options.swap_remove(0).1.into_iter().rev() {
                            r.queue.push((e, bound));
                        }
                    }
                } else {
                    options.remove(0);
                    if options.len() == 1 {
                        for e in options.remove(0).1.into_iter().rev() {
                            r.queue.push((e, bound));
                        }
                    } else {
                        let prompt = format!("choose: {}", options[0].0);
                        r.awaiting = Some(Awaiting::ChooseOne {
                            player,
                            bound,
                            options,
                        });
                        self.pending = Pending::YesNo { player, prompt };
                    }
                }
            }
            other => r.awaiting = other,
        }
        self.resolving = Some(r);
    }
}

/// Queue the pile effects: the chosen pile's, then the unchosen pile's, each with its pile as the
/// previous objects; afterwards the chosen pile stays the previous objects.
fn push_piles(
    r: &mut Resolution,
    chosen_pile: Vec<ObjectId>,
    unchosen_pile: Vec<ObjectId>,
    chosen: Vec<Effect>,
    unchosen: Vec<Effect>,
    bound: Option<PlayerId>,
) {
    let mut seq = vec![Effect::SetPrevious {
        ids: chosen_pile.clone(),
    }];
    seq.extend(chosen);
    seq.push(Effect::SetPrevious { ids: unchosen_pile });
    seq.extend(unchosen);
    seq.push(Effect::SetPrevious { ids: chosen_pile });
    for e in seq.into_iter().rev() {
        r.queue.push((e, bound));
    }
}

fn costx_text(c: &crate::script::CostX) -> String {
    let mut v = vec![];
    if c.life > 0 {
        v.push(format!("{} life", c.life));
    }
    if let Some((n, _)) = &c.discard {
        v.push(format!("discard {n}"));
    }
    if let Some((n, _)) = &c.sacrifice {
        v.push(format!("sacrifice {n}"));
    }
    v.join(", ")
}

fn collect_tokens(effs: &[&Effect], out: &mut Vec<TokenSpec>) {
    for e in effs {
        match e {
            Effect::CreateToken { token, .. } | Effect::Amass { token, .. } => {
                out.push(token.clone())
            }
            Effect::RollDice { results, .. } => {
                for (_, _, effs) in results {
                    collect_tokens(&effs.iter().collect::<Vec<_>>(), out);
                }
            }
            Effect::FlipCoin { win, lose } => {
                collect_tokens(&win.iter().collect::<Vec<_>>(), out);
                collect_tokens(&lose.iter().collect::<Vec<_>>(), out)
            }
            Effect::If { otherwise, .. } if !otherwise.is_empty() => {
                if let Effect::If { effects, .. } = e {
                    collect_tokens(&effects.iter().collect::<Vec<_>>(), out);
                }
                collect_tokens(&otherwise.iter().collect::<Vec<_>>(), out)
            }
            Effect::May { effects }
            | Effect::Unless { effects, .. }
            | Effect::PayThen { effects, .. }
            | Effect::UnlessX { effects, .. }
            | Effect::If { effects, .. } => {
                collect_tokens(&effects.iter().collect::<Vec<_>>(), out)
            }
            _ => {}
        }
    }
}

/// Token specs created by a face's spell, triggers and activated abilities.
pub fn token_specs_of_face(f: &crate::behavior::FaceDef) -> Vec<TokenSpec> {
    let mut all: Vec<&Effect> = vec![];
    if let Some(sp) = &f.spell {
        all.extend(sp.effects.iter());
        for m in &sp.modes {
            all.extend(m.1.iter());
        }
    }
    for t in &f.triggers {
        all.extend(t.effects.iter());
    }
    for a in &f.activated {
        if let ActivatedDef::Ability(a) = a {
            all.extend(a.effects.iter());
        }
    }
    let mut out = vec![];
    collect_tokens(&all, &mut out);
    out
}

/// Compile a token spec into a definition using the regular card compiler.
pub fn compile_token(s: &TokenSpec) -> CardDef {
    compile_token_depth(s, 1)
}

pub(crate) fn compile_token_depth(s: &TokenSpec, depth: u32) -> CardDef {
    let mut text = s.text.clone();
    let kw: Vec<String> = s
        .keywords
        .iter()
        .map(|k| {
            format!("{k:?}")
                .replace("FirstStrike", "First strike")
                .replace("DoubleStrike", "Double strike")
        })
        .collect();
    if !kw.is_empty() {
        text = format!("{}\n{}", kw.join(", "), text);
    }
    let text = text.replace('~', &s.name);
    let mut v = serde_json::json!({
        "oracle_id": format!("token:{}", s.key()),
        "name": s.name,
        "layout": "token",
        "mana_cost": "",
        "type_line": s.type_line,
        "oracle_text": text.trim(),
        "cmc": 0.0,
        "colors": s.colors.chars().map(|c| c.to_string()).collect::<Vec<_>>(),
        "color_identity": s.colors.chars().map(|c| c.to_string()).collect::<Vec<_>>(),
        "keywords": [],
        "legalities": {},
        "set": "tok",
        "collector_number": "0",
    });
    if let (Some(p), Some(t)) = (s.power, s.toughness) {
        v["power"] = p.to_string().into();
        v["toughness"] = t.to_string().into();
    }
    let card = mtg_cards::scryfall::parse_card(&v).expect("token card");
    let mut d = crate::behavior::compile_depth(&card, depth);
    d.is_token = true;
    d
}
