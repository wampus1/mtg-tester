//! Combat: attack and block legality, damage assignment and combat damage (rules 506-511).
//! Damage assignment follows the 2024+ rules: the attacking player divides damage among
//! blockers freely, but must assign lethal damage to all blockers before trampling over.
use crate::behavior::Keyword;
use crate::events::EventKind;
use crate::state::*;
use mtg_cards::CardType;

impl GameState {
    pub fn potential_attackers(&self, p: PlayerId) -> Vec<ObjectId> {
        self.battlefield_of(p)
            .filter(|&id| {
                self.is_creature(id)
                    && !self.obj(id).tapped
                    && !self.summoning_sick(id)
                    && !self.has_kw(id, Keyword::Defender)
                    && !self.restricted(id).0
            })
            .collect()
    }

    pub fn attack_targets(&self, p: PlayerId) -> Vec<AttackTarget> {
        let mut out = vec![];
        for q in self.opponents(p) {
            out.push(AttackTarget::Player(q));
            for id in self.battlefield_of(q) {
                if self.face_of(id).type_line.has(CardType::Planeswalker) {
                    out.push(AttackTarget::Planeswalker(id));
                }
            }
        }
        out
    }

    pub fn attack_defender(&self, t: AttackTarget) -> Option<PlayerId> {
        match t {
            AttackTarget::Player(p) => Some(p),
            AttackTarget::Planeswalker(id) => self.try_obj(id).map(|o| o.controller),
        }
    }

    pub fn can_block(&self, blocker: ObjectId, attacker: ObjectId) -> bool {
        let a = self.chars(attacker);
        let b = self.chars(blocker);
        if a.keywords.has(Keyword::CantBeBlocked) {
            return false;
        }
        if self.restricted(blocker).1 || self.block_forbidden(blocker, attacker) {
            return false;
        }
        if a.keywords.has(Keyword::Flying)
            && !(b.keywords.has(Keyword::Flying) || b.keywords.has(Keyword::Reach))
        {
            return false;
        }
        let b_art = b.types.has(CardType::Artifact);
        if a.keywords.has(Keyword::Fear) && !(b_art || b.colors.contains(mtg_cards::Color::B)) {
            return false;
        }
        if a.keywords.has(Keyword::Intimidate) && !(b_art || (a.colors.0 & b.colors.0) != 0) {
            return false;
        }
        // Shadow: blocks and is blocked only by shadow creatures.
        if a.keywords.has(Keyword::Shadow) != b.keywords.has(Keyword::Shadow) {
            return false;
        }
        if a.keywords.has(Keyword::Horsemanship) && !b.keywords.has(Keyword::Horsemanship) {
            return false;
        }
        if a.keywords.has(Keyword::Skulk) && b.power > a.power {
            return false;
        }
        if Keyword::protected_from(a.keywords, b.colors)
            || self.kx_protected(attacker, Some(blocker))
        {
            return false;
        }
        // Landwalk: unblockable while the defending player controls a land of that type.
        let walks = [
            (Keyword::Swampwalk, "Swamp"),
            (Keyword::Islandwalk, "Island"),
            (Keyword::Forestwalk, "Forest"),
            (Keyword::Mountainwalk, "Mountain"),
            (Keyword::Plainswalk, "Plains"),
        ];
        for (k, land) in walks {
            if a.keywords.has(k)
                && self
                    .battlefield_of(b.controller)
                    .any(|l| self.types_of(l).has(CardType::Land) && self.types_of(l).has_sub(land))
            {
                return false;
            }
        }
        true
    }

    pub(crate) fn next_blocker_decision(&mut self) {
        let Some(c) = self.combat.as_ref() else {
            return;
        };
        let mut defenders: Vec<PlayerId> = c
            .attackers
            .iter()
            .filter_map(|a| self.attack_defender(a.target))
            .collect();
        defenders.sort();
        defenders.dedup();
        for q in self.apnap_from(self.turn.active) {
            if defenders.contains(&q) && !c.defenders_done.contains(&q) {
                let can = self
                    .battlefield_of(q)
                    .any(|b| self.is_creature(b) && !self.obj(b).tapped);
                if can {
                    self.pending = Pending::DeclareBlockers { player: q };
                    return;
                }
            }
        }
    }

    pub(crate) fn finish_blockers(&mut self, p: PlayerId) {
        // Menace: an attacker blocked by exactly one creature has that block removed.
        let attackers = self.combat.as_ref().unwrap().attackers.clone();
        for a in attackers {
            if a.blockers.len() == 1 && self.has_kw(a.id, Keyword::Menace) {
                let b = a.blockers[0];
                let c = self.combat.as_mut().unwrap();
                c.blocks.remove(&b);
                if let Some(x) = c.attackers.iter_mut().find(|x| x.id == a.id) {
                    x.blockers.clear();
                    x.blocked = false;
                }
                self.emit(EventKind::BlockRemoved {
                    blocker: b,
                    reason: "menace requires two or more blockers".into(),
                });
            }
        }
        self.combat.as_mut().unwrap().defenders_done.push(p);
        self.flow = Flow::Priority;
        self.next_blocker_decision();
    }

    pub(crate) fn any_first_strike(&self) -> bool {
        let Some(c) = &self.combat else { return false };
        c.attackers
            .iter()
            .map(|a| a.id)
            .chain(c.blocks.keys().copied())
            .any(|id| {
                let k = self.chars(id).keywords;
                k.has(Keyword::FirstStrike) || k.has(Keyword::DoubleStrike)
            })
    }

    fn deals_damage_now(&self, id: ObjectId) -> bool {
        let k = self.chars(id).keywords;
        let c = self.combat.as_ref().unwrap();
        if self.turn.step == Step::FirstStrikeDamage {
            k.has(Keyword::FirstStrike) || k.has(Keyword::DoubleStrike)
        } else {
            k.has(Keyword::DoubleStrike) || !c.first_strike_dealt.contains(&id)
        }
    }

    /// Damage that counts as lethal for `blocker` from `attacker` given already-assigned damage.
    fn lethal_for(&self, attacker: ObjectId, blocker: ObjectId) -> i32 {
        let ch = self.chars(blocker);
        let o = self.obj(blocker);
        if self.has_kw(attacker, Keyword::Deathtouch) {
            return if o.deathtouch_damaged || o.damage >= ch.toughness {
                0
            } else {
                1
            };
        }
        (ch.toughness - o.damage).max(0)
    }

    /// Candidate assignments: for each ordering of blockers (up to 6), assign lethal damage in
    /// that order; leftover goes to the player (trample) or the last blocker.
    fn assignment_options(&self, a: &AttackerInfo) -> Vec<Vec<(DamageTarget, i32)>> {
        let power = self.chars(a.id).power.max(0);
        let trample = self.has_kw(a.id, Keyword::Trample);
        let defender = self.attack_defender(a.target);
        let blockers = a.blockers.clone();
        let mut perms: Vec<Vec<ObjectId>> = vec![];
        permute(&blockers, &mut vec![], &mut perms, 6);
        let mut opts: Vec<Vec<(DamageTarget, i32)>> = vec![];
        for order in perms {
            let mut left = power;
            let mut v: Vec<(DamageTarget, i32)> = vec![];
            for &b in &order {
                let l = self.lethal_for(a.id, b).min(left);
                if l > 0 {
                    v.push((DamageTarget::Object(b), l));
                }
                left -= l;
            }
            if left > 0 {
                if trample {
                    let t = match a.target {
                        AttackTarget::Player(p) => DamageTarget::Player(p),
                        AttackTarget::Planeswalker(o) => DamageTarget::Object(o),
                    };
                    let _ = defender;
                    v.push((t, left));
                } else if let Some(&last) = order.last() {
                    if let Some(e) = v.iter_mut().find(|(t, _)| *t == DamageTarget::Object(last)) {
                        e.1 += left;
                    } else {
                        v.push((DamageTarget::Object(last), left));
                    }
                }
            }
            v.sort();
            if !opts.contains(&v) {
                opts.push(v);
            }
        }
        opts
    }

    pub(crate) fn start_damage(&mut self) {
        let Some(c) = self.combat.as_mut() else {
            return;
        };
        c.assignments.clear();
        self.continue_damage();
    }

    pub(crate) fn continue_damage(&mut self) {
        let attackers = self.combat.as_ref().unwrap().attackers.clone();
        for a in &attackers {
            if self
                .combat
                .as_ref()
                .unwrap()
                .assignments
                .contains_key(&a.id)
                || !self.deals_damage_now(a.id)
            {
                continue;
            }
            if a.blocked
                && (a.blockers.len() > 1
                    || (self.has_kw(a.id, Keyword::Trample) && !a.blockers.is_empty()))
            {
                let opts = self.assignment_options(a);
                if opts.len() > 1 {
                    let ctrl = self.obj(a.id).controller;
                    self.pending = Pending::AssignDamage {
                        player: ctrl,
                        attacker: a.id,
                        options: opts,
                    };
                    return;
                }
                let o = opts.into_iter().next().unwrap_or_default();
                self.combat.as_mut().unwrap().assignments.insert(a.id, o);
            }
        }
        self.apply_combat_damage();
    }

    fn apply_combat_damage(&mut self) {
        let c = self.combat.clone().unwrap();
        let mut hits: Vec<(ObjectId, DamageTarget, i32)> = vec![];
        for a in &c.attackers {
            if !self.deals_damage_now(a.id) {
                continue;
            }
            let power = self.chars(a.id).power;
            if power <= 0 {
                continue;
            }
            if !a.blocked {
                let t = match a.target {
                    AttackTarget::Player(p) => DamageTarget::Player(p),
                    AttackTarget::Planeswalker(o) => DamageTarget::Object(o),
                };
                hits.push((a.id, t, power));
            } else if let Some(asg) = c.assignments.get(&a.id) {
                for (t, n) in asg {
                    hits.push((a.id, *t, *n));
                }
            } else if let Some(&b) = a.blockers.first() {
                hits.push((a.id, DamageTarget::Object(b), power));
            } else if self.has_kw(a.id, Keyword::Trample) {
                // Blocked, but all blockers were removed: trample assigns all to the player.
                if let AttackTarget::Player(p) = a.target {
                    hits.push((a.id, DamageTarget::Player(p), power));
                }
            }
        }
        for (&b, &att) in &c.blocks {
            if self
                .try_obj(b)
                .map(|o| o.zone != Zone::Battlefield)
                .unwrap_or(true)
                || !self.deals_damage_now(b)
            {
                continue;
            }
            if !c.attackers.iter().any(|a| a.id == att) {
                continue;
            }
            let power = self.chars(b).power;
            if power > 0 {
                hits.push((b, DamageTarget::Object(att), power));
            }
        }
        // All combat damage is dealt simultaneously.
        for (src, t, n) in &hits {
            self.deal_damage(*src, *t, *n, true);
        }
        if self.turn.step == Step::FirstStrikeDamage {
            let ids: Vec<ObjectId> = hits.iter().map(|h| h.0).collect();
            let cm = self.combat.as_mut().unwrap();
            for id in ids {
                if !cm.first_strike_dealt.contains(&id) {
                    cm.first_strike_dealt.push(id);
                }
            }
        }
        self.flow = Flow::Priority;
    }

    /// Deal damage from a source (rules 120.3).
    pub fn deal_damage(&mut self, src: ObjectId, t: DamageTarget, n: i32, combat: bool) {
        if n <= 0 {
            return;
        }
        let mut n = self.modified_damage(src, t, n, combat);
        // Prevention shields ("prevent the next N damage ... this turn").
        if !self.prevention.is_empty() {
            let turn = self.turn.number;
            self.prevention.retain(|x| x.2 == turn && x.1 > 0);
            for sh in self.prevention.iter_mut().filter(|x| x.0 == t) {
                let k = sh.1.min(n);
                sh.1 -= k;
                n -= k;
            }
        }
        if n <= 0 {
            return;
        }
        if self.try_obj(src).is_none() {
            // Source left the game (last known information not tracked): plain damage.
            match t {
                DamageTarget::Player(p) => self.change_life(p, -n, "damage"),
                DamageTarget::Object(o) => {
                    if self
                        .try_obj(o)
                        .map(|x| x.zone == Zone::Battlefield)
                        .unwrap_or(false)
                    {
                        self.obj_mut(o).damage += n;
                    }
                }
            }
            return;
        }
        let ch = self.chars(src);
        if let DamageTarget::Object(o) = t {
            if self
                .try_obj(o)
                .map(|x| x.zone == Zone::Battlefield)
                .unwrap_or(false)
                && (Keyword::protected_from(self.chars(o).keywords, ch.colors)
                    || self.kx_protected(o, Some(src)))
            {
                return; // protection: damage from sources of that color is prevented
            }
        }
        let src_name = ch.name.clone();
        let infect = ch.keywords.has(Keyword::Infect);
        let wither = ch.keywords.has(Keyword::Wither);
        let deathtouch = ch.keywords.has(Keyword::Deathtouch);
        let tname = match t {
            DamageTarget::Player(p) => self.player(p).name.clone(),
            DamageTarget::Object(o) => self.name(o),
        };
        self.emit(EventKind::Damage {
            source: src,
            source_name: src_name.clone(),
            target: tname,
            amount: n,
            combat,
        });
        self.on_damage_event(src, t, n, combat);
        match t {
            DamageTarget::Player(p) => {
                if infect {
                    self.player_mut(p).poison += n as u32;
                    let total = self.player(p).poison;
                    self.emit(EventKind::Poison { player: p, total });
                } else {
                    self.change_life(p, -n, if combat { "combat damage" } else { "damage" });
                }
                self.on_damage_to_player(src);
                if combat {
                    self.on_combat_damage_to_player(src, p);
                    if let Some(key) = self.try_obj(src).and_then(|o| o.commander) {
                        let e = self.player_mut(p).commander_damage.entry(key).or_insert(0);
                        *e += n;
                        let total = *e;
                        self.emit(EventKind::CommanderDamage {
                            player: p,
                            commander: src_name,
                            total,
                        });
                    }
                }
            }
            DamageTarget::Object(o) => {
                if self
                    .try_obj(o)
                    .map(|x| x.zone != Zone::Battlefield)
                    .unwrap_or(true)
                {
                    return;
                }
                let f = self.face_of(o);
                if f.type_line.has(CardType::Planeswalker) && !f.type_line.has(CardType::Creature) {
                    *self
                        .obj_mut(o)
                        .counters
                        .entry(CounterKind::Loyalty)
                        .or_insert(0) -= n;
                } else if f.type_line.has(CardType::Battle) && !f.type_line.has(CardType::Creature)
                {
                    *self
                        .obj_mut(o)
                        .counters
                        .entry(CounterKind::Defense)
                        .or_insert(0) -= n;
                } else if infect || wither {
                    *self
                        .obj_mut(o)
                        .counters
                        .entry(CounterKind::MinusOne)
                        .or_insert(0) += n;
                } else {
                    let ob = self.obj_mut(o);
                    ob.damage += n;
                    if deathtouch {
                        ob.deathtouch_damaged = true;
                    }
                }
                if deathtouch && (infect || wither) {
                    self.obj_mut(o).deathtouch_damaged = true;
                }
                self.kx_note_damage(src, o);
                if combat {
                    self.on_combat_damage_to_object(src, o);
                }
            }
        }
        if ch.keywords.has(Keyword::Lifelink) {
            let ctrl = ch.controller;
            self.change_life(ctrl, n, "lifelink");
        }
    }
}

fn permute(items: &[ObjectId], cur: &mut Vec<ObjectId>, out: &mut Vec<Vec<ObjectId>>, cap: usize) {
    if out.len() >= cap {
        return;
    }
    if cur.len() == items.len() {
        out.push(cur.clone());
        return;
    }
    for &x in items {
        if !cur.contains(&x) {
            cur.push(x);
            permute(items, cur, out, cap);
            cur.pop();
        }
    }
}
