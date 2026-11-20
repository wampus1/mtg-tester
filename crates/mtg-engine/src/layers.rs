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
        })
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
            StaticDef::GrantMana { .. } | StaticDef::NoMaxHandSize => {}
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
        }
    }

    /// Permanents with static abilities, sorted by timestamp.
    pub fn static_sources(&self) -> Vec<ObjectId> {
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
        // 7a: characteristic-defining abilities.
        if let Some(sel) = &f.cda_count {
            let n = self.count_matching(sel, o.controller, Some(id));
            c.power = n;
            if !f.cda_power_only {
                c.toughness = n;
            }
        }
        if let Some(sel) = &f.pump_per {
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
        for e in self.eot_pumps.iter().filter(|e| e.object == id) {
            c.keywords = c.keywords.union(e.keywords);
            pt_mods.push((e.power, e.toughness));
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
    }
    pub fn has_kw(&self, id: ObjectId, k: Keyword) -> bool {
        self.chars(id).keywords.has(k)
    }
}
