//! Actions, legal-action enumeration and application.
use crate::behavior::{ActivatedDef, Keyword, ManaProd};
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
    PlayLand { card: ObjectId, face: u8 },
    Cast { card: ObjectId, face: u8, x: u32, targets: Vec<Target> },
    Activate { source: ObjectId, ability: u8, targets: Vec<Target> },
    Attack { attacker: ObjectId, target: AttackTarget },
    Block { blocker: ObjectId, attacker: ObjectId },
    FinishDeclaration,
    ChooseOption(u32),
    Discard(ObjectId),
    Concede,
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

    pub fn mana_sources(&self, p: PlayerId) -> Vec<ManaSource> {
        let mut out = vec![];
        for id in self.battlefield_of(p) {
            let o = self.obj(id);
            if o.tapped {
                continue;
            }
            let f = self.face_of(id);
            if f.mana_abilities.is_empty() {
                continue;
            }
            let creature = f.type_line.has(CardType::Creature);
            if creature && self.summoning_sick(id) {
                continue;
            }
            let mut options = vec![];
            for m in &f.mana_abilities {
                if !m.tap {
                    continue;
                }
                let colors = ManaTypeSet::of(&ManaType::COLORS);
                let (slots, same) = match &m.prod {
                    ManaProd::Fixed(v) => (v.iter().map(|t| OutputSlot { choices: ManaTypeSet::of(&[*t]) }).collect(), false),
                    ManaProd::OneOf(s) => (vec![OutputSlot { choices: *s }], false),
                    ManaProd::AnyOneColor(n) => (vec![OutputSlot { choices: colors }; *n as usize], true),
                    ManaProd::AnyCombination(n) => (vec![OutputSlot { choices: colors }; *n as usize], false),
                    ManaProd::CommanderIdentity => {
                        let ids: Vec<ManaType> = self.player(p).commander_identity.iter().map(ManaType::from_color).collect();
                        if ids.is_empty() {
                            continue;
                        }
                        (vec![OutputSlot { choices: ManaTypeSet::of(&ids) }], false)
                    }
                };
                if m.life > 0 && self.player(p).life <= m.life as i32 {
                    // Paying life is allowed down to 0 but the solver avoids suicidal payments.
                    continue;
                }
                let flex: u32 = slots.iter().map(|s: &OutputSlot| s.choices.count()).max().unwrap_or(1);
                options.push(SourceOption { slots, same_type: same, life_cost: m.life, extra_harm: 0.01 * (flex.saturating_sub(1)) as f64 });
            }
            if options.is_empty() {
                continue;
            }
            let base = if creature { 2.5 } else if f.type_line.has(CardType::Land) { 1.0 } else { 1.2 };
            out.push(ManaSource { id: id.0, options, base_harm: base, snow: f.type_line.has_super(Supertype::Snow) });
        }
        out
    }

    pub fn find_payment(&self, p: PlayerId, cost: &ManaCost) -> Option<mana::Payment> {
        let sources = self.mana_sources(p);
        let avail: usize = self.player(p).pool.len() + sources.iter().map(|s| s.options.iter().map(|o| o.slots.len()).max().unwrap_or(0)).sum::<usize>();
        let min_units = cost.symbols.iter().filter(|s| !matches!(s, mtg_cards::ManaSymbol::Phyrexian(_) | mtg_cards::ManaSymbol::HybridPhyrexian(..) | mtg_cards::ManaSymbol::X)).map(|s| match s {
            mtg_cards::ManaSymbol::Generic(n) => *n as usize,
            _ => 1,
        }).sum::<usize>();
        if avail < min_units {
            return None;
        }
        mana::solve(&mana::SolveRequest { cost, pool: &self.player(p).pool, sources: &sources, life: self.player(p).life as i64, allow_phyrexian_life: true, node_budget: self.config.caps.solver_nodes })
    }

    /// Total mana units potentially available (pool + untapped sources), ignoring colors.
    pub fn mana_available(&self, p: PlayerId) -> u32 {
        (self.player(p).pool.len() + self.mana_sources(p).iter().map(|s| s.options.iter().map(|o| o.slots.len()).max().unwrap_or(0)).sum::<usize>()) as u32
    }

    fn pay(&mut self, p: PlayerId, pay: &mana::Payment) {
        let mut sources = vec![];
        let mut produced = vec![];
        for a in &pay.activations {
            let id = ObjectId(a.source);
            self.obj_mut(id).tapped = true;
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
        let life = pay.phyrexian_life + pay.ability_life;
        if life > 0 {
            self.change_life(p, -(life as i32), "paid life");
        }
        self.emit(EventKind::ManaPaid { player: p, sources, produced, life, budget_hit: pay.budget_hit });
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
    pub fn spell_cost(&self, _p: PlayerId, card: ObjectId, face: u8, x: u32) -> ManaCost {
        let o = self.obj(card);
        let d = &self.defs[o.def as usize];
        let mut cost = d.faces[face as usize].mana_cost.with_x(x);
        if o.zone == Zone::Command {
            if let Some((owner, idx)) = o.commander {
                cost = cost.plus_generic(2 * self.player(owner).commander_casts[idx as usize]);
            }
        }
        cost
    }

    fn aura_targets(&self, p: PlayerId, card: ObjectId, face: u8) -> Vec<Target> {
        let d = self.def_of(card);
        let Some(filter) = &d.faces[face as usize].enchant else { return vec![] };
        self.zones
            .battlefield
            .iter()
            .copied()
            .filter(|&t| {
                let tf = self.face_of(t);
                let types_ok = filter.types.is_empty() || filter.types.iter().any(|ty| tf.type_line.has(*ty));
                let ctrl_ok = !filter.you_control || self.obj(t).controller == p;
                types_ok && ctrl_ok && self.can_target(p, t)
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
        candidates.extend(self.zones.command.iter().copied().filter(|&c| self.obj(c).owner == p && self.obj(c).commander.is_some()));
        let sorcery_ok = self.can_sorcery_speed(p);
        let avail = self.mana_available(p);
        for card in candidates {
            let d = self.def_of(card);
            for face in d.playable_faces() {
                let f = &d.faces[face as usize];
                if f.type_line.has(CardType::Land) || !f.mana_cost.exists {
                    continue;
                }
                let instant = f.type_line.has(CardType::Instant) || f.keywords.has(Keyword::Flash);
                if !instant && !sorcery_ok {
                    continue;
                }
                if f.type_line.has_sub("Aura") && f.enchant.is_none() {
                    continue;
                }
                let base_mv = self.spell_cost(p, card, face, 0).mana_value();
                if base_mv > avail {
                    continue;
                }
                let xs: Vec<u32> = if f.mana_cost.x_count() > 0 {
                    let xc = f.mana_cost.x_count();
                    (0..=((avail - base_mv) / xc).min(20)).collect()
                } else {
                    vec![0]
                };
                let target_sets: Vec<Vec<Target>> = if f.type_line.has_sub("Aura") {
                    self.aura_targets(p, card, face).into_iter().map(|t| vec![t]).collect()
                } else {
                    vec![vec![]]
                };
                if target_sets.is_empty() {
                    continue;
                }
                for x in xs {
                    let cost = self.spell_cost(p, card, face, x);
                    if self.find_payment(p, &cost).is_none() {
                        // Larger X will not be payable either.
                        break;
                    }
                    for t in &target_sets {
                        out.push(Action::Cast { card, face, x, targets: t.clone() });
                    }
                }
            }
        }
    }

    fn land_actions(&self, p: PlayerId, out: &mut Vec<Action>) {
        if !self.can_sorcery_speed(p) {
            return;
        }
        let pl = self.player(p);
        if pl.lands_played >= pl.land_plays_allowed {
            return;
        }
        for &card in self.hand(p) {
            let d = self.def_of(card);
            for face in d.playable_faces() {
                if d.faces[face as usize].type_line.has(CardType::Land) {
                    out.push(Action::PlayLand { card, face });
                }
            }
        }
    }

    fn activate_actions(&self, p: PlayerId, out: &mut Vec<Action>) {
        let sorcery_ok = self.can_sorcery_speed(p);
        for src in self.battlefield_of(p).collect::<Vec<_>>() {
            for (i, a) in self.face_of(src).activated.iter().enumerate() {
                match a {
                    ActivatedDef::Equip { cost } => {
                        if !sorcery_ok || self.find_payment(p, cost).is_none() {
                            continue;
                        }
                        for t in self.battlefield_of(p).collect::<Vec<_>>() {
                            if t != src && self.is_creature(t) && self.obj(src).attached_to != Some(t) && self.can_target(p, t) {
                                out.push(Action::Activate { source: src, ability: i as u8, targets: vec![Target::Object(t)] });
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
                out.push(Action::FinishDeclaration);
                let combat = self.combat.as_ref().unwrap();
                let targets = self.attack_targets(*player);
                for id in self.potential_attackers(*player) {
                    if combat.attackers.iter().any(|a| a.id == id) {
                        continue;
                    }
                    for t in &targets {
                        out.push(Action::Attack { attacker: id, target: *t });
                    }
                }
            }
            Pending::DeclareBlockers { player } => {
                out.push(Action::FinishDeclaration);
                let combat = self.combat.as_ref().unwrap();
                for b in self.battlefield_of(*player).collect::<Vec<_>>() {
                    if !self.is_creature(b) || self.obj(b).tapped || combat.blocks.contains_key(&b) {
                        continue;
                    }
                    for a in &combat.attackers {
                        if self.attack_defender(a.target) != Some(*player) {
                            continue;
                        }
                        if self.can_block(b, a.id) {
                            out.push(Action::Block { blocker: b, attacker: a.id });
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
        }
        out
    }

    /// Apply an action for the pending decision, then run the game until the next decision.
    pub fn apply(&mut self, action: Action) -> Result<(), ActionError> {
        if self.is_over() {
            return Err(ActionError::GameOver);
        }
        let Some(p) = self.pending.player() else { return Err(ActionError::GameOver) };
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
            self.emit(EventKind::Decision { player: p, action: format!("{:?}", action) });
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
                self.emit(EventKind::PutOnBottom { player: p, card: c, name });
                if remaining > 1 {
                    self.pending = Pending::Bottom { player: p, remaining: remaining - 1 };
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
                self.emit(EventKind::LandPlayed { player: p, card: new, name });
                self.turn.passes = 0;
            }
            (Pending::Priority { .. }, Action::Cast { card, face, x, targets }) => self.cast(p, card, face, x, targets),
            (Pending::Priority { .. }, Action::Activate { source, ability, targets }) => {
                let a = self.face_of(source).activated[ability as usize].clone();
                match a {
                    ActivatedDef::Equip { cost } => {
                        let pay = self.find_payment(p, &cost).expect("legal action must be payable");
                        self.pay(p, &pay);
                        let name = self.name(source);
                        self.emit(EventKind::AbilityActivated { player: p, source, name, ability: format!("Equip {cost}") });
                        self.zones.stack.push(StackItem::Ability(AbilityOnStack { source, controller: p, kind: AbilityKind::Equip, targets }));
                    }
                }
                self.turn.passes = 0;
            }
            (Pending::DeclareAttackers { .. }, Action::Attack { attacker, target }) => {
                if !self.has_kw(attacker, Keyword::Vigilance) {
                    self.obj_mut(attacker).tapped = true;
                }
                let name = self.name(attacker);
                let tname = match target {
                    AttackTarget::Player(q) => self.player(q).name.clone(),
                    AttackTarget::Planeswalker(o) => self.name(o),
                };
                self.combat.as_mut().unwrap().attackers.push(AttackerInfo { id: attacker, target, blocked: false, blockers: vec![] });
                self.emit(EventKind::Attack { attacker, name, target: tname });
                self.pending = Pending::DeclareAttackers { player: p };
            }
            (Pending::DeclareAttackers { .. }, Action::FinishDeclaration) => {
                self.flow = Flow::Priority;
            }
            (Pending::DeclareBlockers { .. }, Action::Block { blocker, attacker }) => {
                let c = self.combat.as_mut().unwrap();
                c.blocks.insert(blocker, attacker);
                if let Some(a) = c.attackers.iter_mut().find(|a| a.id == attacker) {
                    a.blocked = true;
                    a.blockers.push(blocker);
                }
                let name = self.name(blocker);
                self.emit(EventKind::Block { blocker, attacker, name });
                self.pending = Pending::DeclareBlockers { player: p };
            }
            (Pending::DeclareBlockers { .. }, Action::FinishDeclaration) => {
                self.finish_blockers(p);
            }
            (Pending::AssignDamage { attacker, options, .. }, Action::ChooseOption(i)) => {
                self.combat.as_mut().unwrap().assignments.insert(attacker, options[i as usize].clone());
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
                        self.emit(EventKind::Sba { action: "legend rule".into(), object: Some(c) });
                        self.move_to(c, Zone::Graveyard(owner), false);
                    }
                }
            }
            (Pending::Discard { remaining, .. }, Action::Discard(c)) => {
                let name = self.name(c);
                self.move_to(c, Zone::Graveyard(p), false);
                self.emit(EventKind::Discard { player: p, card: c, name });
                if remaining > 1 {
                    self.pending = Pending::Discard { player: p, remaining: remaining - 1 };
                }
            }
            (pending, action) => panic!("apply_unchecked: action {action:?} does not fit pending {pending:?}"),
        }
        self.check_caps();
        self.advance();
    }

    fn cast(&mut self, p: PlayerId, card: ObjectId, face: u8, x: u32, targets: Vec<Target>) {
        let from = self.obj(card).zone;
        let cost = self.spell_cost(p, card, face, x);
        let pay = self.find_payment(p, &cost).expect("legal cast must be payable");
        let name = self.def_of(card).faces[face as usize].name.clone();
        let mv = self.def_of(card).faces[face as usize].mana_cost.mana_value() + x * self.def_of(card).faces[face as usize].mana_cost.x_count();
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
        }
        self.pay(p, &pay);
        self.player_mut(p).spells_cast_this_turn += 1;
        self.emit(EventKind::SpellCast { player: p, card: new, name, cost: cost.to_string(), mana_value: mv, from, x });
        self.turn.passes = 0;
        if self.zones.stack.len() as u32 > self.config.caps.stack_depth {
            self.cap_hit("stack_depth", self.config.caps.stack_depth as u64);
        }
    }

    fn pass_priority(&mut self, p: PlayerId) {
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
        let Some(item) = self.zones.stack.last().cloned() else { return };
        match item {
            StackItem::Spell(id) => {
                let name = self.name(id);
                let o = self.obj(id).clone();
                let f = self.face_of(id).clone();
                if f.is_permanent() {
                    // Aura: target must still be legal.
                    if f.type_line.has_sub("Aura") {
                        let ok = match o.targets.first() {
                            Some(Target::Object(t)) => self.try_obj(*t).map(|t_o| t_o.zone == Zone::Battlefield).unwrap_or(false),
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
                    self.enter_battlefield(new, o.controller);
                    if f.type_line.has_sub("Aura") {
                        if let Some(Target::Object(t)) = o.targets.first() {
                            self.obj_mut(new).attached_to = Some(*t);
                            self.emit(EventKind::Attach { attachment: new, to: *t });
                        }
                    }
                } else {
                    // Non-permanent spell: effects run here (inert for stubbed cards).
                    self.emit(EventKind::Resolve { card: id, name });
                    self.move_to(id, Zone::Graveyard(o.owner), false);
                }
            }
            StackItem::Ability(ab) => {
                self.zones.stack.pop();
                match ab.kind {
                    AbilityKind::Equip => {
                        let ok_src = self.try_obj(ab.source).map(|s| s.zone == Zone::Battlefield && s.controller == ab.controller).unwrap_or(false);
                        if let Some(Target::Object(t)) = ab.targets.first() {
                            let ok_t = self.try_obj(*t).map(|o| o.zone == Zone::Battlefield && o.controller == ab.controller).unwrap_or(false) && self.is_creature(*t);
                            if ok_src && ok_t {
                                let ts = self.new_timestamp();
                                let s = self.obj_mut(ab.source);
                                s.attached_to = Some(*t);
                                s.timestamp = ts;
                                self.emit(EventKind::Attach { attachment: ab.source, to: *t });
                            }
                        }
                    }
                }
            }
        }
    }

    /// Set up a permanent that just entered the battlefield.
    pub(crate) fn enter_battlefield(&mut self, id: ObjectId, controller: PlayerId) {
        let f = self.face_of(id).clone();
        let turn = self.turn.number;
        let o = self.obj_mut(id);
        o.controller = controller;
        o.controlled_since = turn;
        o.tapped = f.enters_tapped;
        if let Some(l) = f.loyalty {
            o.counters.insert(CounterKind::Loyalty, l);
        }
        if let Some(d) = f.defense {
            o.counters.insert(CounterKind::Defense, d);
        }
    }
}
