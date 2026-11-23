//! Keyword, static-ability and replacement-effect extensions: cost taxes ("spells cost {1}
//! more"), "if it would die this turn, exile it instead", counters a permanent enters with in a
//! computed amount, and the other mechanics in this module.
//!
//! The data lives in one field each on [`crate::behavior::FaceDef`] (`kx`), on
//! [`crate::state::GameState`] (`kx`), one variant of [`crate::behavior::StaticDef`] and one of
//! [`crate::script::Effect`], so the rest of the engine needs only small hooks.
use crate::behavior::StaticDef;
use crate::script::{Amount, Condition, ObjRef, Selector, Who};
use crate::state::*;
use mtg_cards::ManaCost;
use serde::{Deserialize, Serialize};

/// Per-face data for the mechanics of this module.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FaceExt {
    /// "Start your engines!": your speed starts at 1.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start_engines: bool,
    /// Daybound / nightbound faces (day and night transform them).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub daybound: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nightbound: bool,
    /// Counters the permanent enters with, in a computed amount ("enters with X +1/+1 counters,
    /// where X is ..."): (Forge counter name, amount).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub etb_counters: Vec<(String, Amount)>,
    /// "This spell costs {N} more to cast [as long as ...]".
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub self_tax: Vec<(u32, Option<Condition>)>,
    /// Morph / megamorph / disguise: may be cast face down for {3} as a 2/2 creature and turned
    /// face up for this cost.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub morph: Option<Morph>,
    /// Protection from sources matching these selectors (artifacts, multicolored, a subtype,
    /// everything); colors use the protection keywords.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub protections: Vec<Selector>,
    /// "If this would be put into a graveyard [from the battlefield], put it ... instead".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_grave_replace: Option<GraveReplace>,
    /// "If this is in your opening hand, you may begin the game with it on the battlefield."
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub opening_hand_battlefield: bool,
}

/// Where a card goes instead of a graveyard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraveReplace {
    /// Only when it would go there from the battlefield ("would die").
    #[serde(default)]
    pub from_battlefield: bool,
    /// "exile" | "hand" | "library_shuffle"
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Morph {
    /// Cost to turn it face up.
    pub cost: ManaCost,
    /// Megamorph: it gets a +1/+1 counter as it is turned face up.
    #[serde(default)]
    pub mega: bool,
}

/// Label of the alternative cost that casts a card face down.
pub const FACE_DOWN_ALT: &str = "face down";

/// The characteristics of a face-down permanent or spell: a nameless 2/2 colorless creature with
/// no abilities and no mana cost (rule 708.2).
pub static FACE_DOWN: once_cell::sync::Lazy<crate::behavior::FaceDef> =
    once_cell::sync::Lazy::new(|| crate::behavior::FaceDef {
        name: String::new(),
        mana_cost: ManaCost::none(),
        type_line: mtg_cards::TypeLine::parse("Creature"),
        power: Some(2),
        toughness: Some(2),
        ..Default::default()
    });

/// Triggered-ability events of this module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum KwTrigger {
    /// A permanent matching the selector is turned face up (`self_only`: this one).
    TurnedFaceUp(Selector),
    /// A permanent matching the selector transforms (`self_only`: this one).
    Transformed(Selector),
}

/// Does any face of the card transform or flip itself (so the layout is represented)?
pub fn faces_change_state(faces: &[crate::behavior::FaceDef]) -> bool {
    faces.iter().any(|f| {
        serde_json::to_string(f)
            .map(|s| s.contains("\"SetState\"") || s.contains("\"EnterTransformed\""))
            .unwrap_or(false)
    })
}

/// Static abilities of this module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum KwStatic {
    /// Spells matching `filter` cast by `caster` (relative to the source's controller) cost
    /// `cost` more (Thalia, Sphere of Resistance, the Leeches). `your_turn`: only during the
    /// source controller's turn.
    RaiseCost {
        filter: Selector,
        caster: Who,
        cost: ManaCost,
        #[serde(default)]
        your_turn: bool,
    },
    /// "If a card matching `filter` would be put into a graveyard [from the battlefield],
    /// put it ... instead" (Rest in Peace, Leyline of the Void, Anafenza).
    GraveReplace {
        filter: Selector,
        replace: GraveReplace,
    },
}

/// Effects of this module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum KwEffect {
    /// "If that creature would die this turn, exile it instead." `damaged_only`: only the
    /// objects this source dealt damage to this turn ("a creature dealt damage this way");
    /// `creature_only`: only creatures.
    ExileIfDies {
        what: ObjRef,
        #[serde(default)]
        damaged_only: bool,
        #[serde(default)]
        creature_only: bool,
    },
    /// Turn this face-down permanent face up (a special action: it doesn't use the stack).
    TurnFaceUp,
    /// This permanent transforms (double-faced) or flips (`flip`: flip cards, one way only).
    SetState { flip: bool },
    /// The objects, put onto the battlefield by the next effect, enter transformed.
    EnterTransformed { what: ObjRef },
    /// Cumulative upkeep: put an age counter on this, then sacrifice it unless you pay `cost`
    /// for each age counter on it.
    CumulativeUpkeep { cost: ManaCost },
}

impl KwEffect {
    pub fn describe(&self) -> String {
        match self {
            KwEffect::ExileIfDies { what, .. } => {
                format!("if {what:?} would die this turn, exile it instead")
            }
            KwEffect::TurnFaceUp => "turn this face up".into(),
            KwEffect::SetState { flip: true } => "flip this".into(),
            KwEffect::SetState { flip: false } => "transform this".into(),
            KwEffect::EnterTransformed { what } => format!("{what:?} enters transformed"),
            KwEffect::CumulativeUpkeep { cost } => format!("cumulative upkeep {cost}"),
        }
    }
    /// Shift target indices by `k` (multi-target expansion).
    pub fn offset_targets(&mut self, k: u8) {
        match self {
            KwEffect::ExileIfDies { what, .. } => {
                if let ObjRef::Target(i) = what {
                    *i += k;
                }
            }
            KwEffect::EnterTransformed { what } => {
                if let ObjRef::Target(i) = what {
                    *i += k;
                }
            }
            KwEffect::TurnFaceUp
            | KwEffect::SetState { .. }
            | KwEffect::CumulativeUpkeep { .. } => {}
        }
    }
}

/// Per-game state of this module.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GameExt {
    /// Objects exiled instead if they would die during the given turn.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exile_if_dies: Vec<(ObjectId, u32)>,
    /// Damage dealt to objects this turn: (source, recipient, turn).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub damaged: Vec<(ObjectId, ObjectId, u32)>,
    /// Libraries to shuffle after a replaced zone change ("shuffle it into its owner's library").
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shuffle_after: Vec<PlayerId>,
    /// Face-down spells and permanents.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub face_down: Vec<ObjectId>,
    /// Cards that enter the battlefield transformed when they next move there.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub enter_transformed: Vec<ObjectId>,
}

impl GameState {
    /// Is this object face down?
    pub fn is_face_down(&self, id: ObjectId) -> bool {
        !self.kx.face_down.is_empty() && self.kx.face_down.contains(&id)
    }

    /// After `move_to` moved `old` (in zone `from`) to `new` in zone `to`: a face-down spell
    /// that resolves stays face down; anything else that changes zones is turned face up.
    pub(crate) fn kx_moved(&mut self, old: ObjectId, new: ObjectId, from: Zone, to: Zone) {
        if let Zone::Library(p) = to {
            if let Some(i) = self.kx.shuffle_after.iter().position(|&x| x == p) {
                self.kx.shuffle_after.remove(i);
                self.shuffle_library(p);
            }
        }
        if let Some(i) = self.kx.enter_transformed.iter().position(|&x| x == old) {
            self.kx.enter_transformed.remove(i);
            let d = &self.defs[self.obj(new).def as usize];
            if to == Zone::Battlefield
                && d.layout == mtg_cards::Layout::Transform
                && d.faces.len() >= 2
            {
                self.obj_mut(new).face = 1;
            }
        }
        if let Some(i) = self.kx.face_down.iter().position(|&x| x == old) {
            self.kx.face_down.remove(i);
            if from == Zone::Stack && to == Zone::Battlefield {
                self.kx.face_down.push(new);
            }
        }
    }

    /// A spell was just put on the stack with alternative cost `alt`: casting it face down.
    pub(crate) fn kx_cast(&mut self, id: ObjectId, face: u8, alt: u8) {
        if alt == 0 {
            return;
        }
        let f = &self.defs[self.obj(id).def as usize].faces[face as usize];
        if f.alt_costs
            .get((alt - 1) as usize)
            .map(|a| a.label == FACE_DOWN_ALT)
            .unwrap_or(false)
        {
            self.kx.face_down.push(id);
        }
    }

    /// Activated abilities this module adds to a permanent (turning a face-down one face up).
    pub(crate) fn kx_extra_activated(
        &self,
        id: ObjectId,
        v: &mut Vec<crate::behavior::ActivatedDef>,
    ) {
        if !self.is_face_down(id) {
            return;
        }
        let d = &self.defs[self.obj(id).def as usize];
        if let Some(m) = &d.faces[0].kx.morph {
            v.push(crate::behavior::ActivatedDef::Ability(
                crate::script::AbilityDef {
                    cost: crate::script::CostDef {
                        mana: Some(m.cost.clone()),
                        ..Default::default()
                    },
                    sorcery_speed: false,
                    zone: crate::script::AbilityZone::Battlefield,
                    targets: vec![],
                    effects: vec![crate::script::Effect::Kw(KwEffect::TurnFaceUp)],
                    text: format!("Turn face up {}", m.cost),
                },
            ));
        }
    }

    /// Special actions (no stack): after their costs are paid, do them now. True if handled.
    pub(crate) fn kx_special_action(
        &mut self,
        source: ObjectId,
        ab: &crate::script::AbilityDef,
    ) -> bool {
        if ab.effects == [crate::script::Effect::Kw(KwEffect::TurnFaceUp)] {
            self.kx_turn_face_up(source);
            return true;
        }
        false
    }

    /// Turn a face-down permanent face up.
    pub fn kx_turn_face_up(&mut self, id: ObjectId) {
        let Some(i) = self.kx.face_down.iter().position(|&x| x == id) else {
            return;
        };
        self.kx.face_down.remove(i);
        self.bf_version += 1;
        let mega = self.defs[self.obj(id).def as usize].faces[0]
            .kx
            .morph
            .as_ref()
            .map(|m| m.mega)
            .unwrap_or(false);
        self.obj_mut(id).face = 0;
        if mega {
            let n = self.modified_quantity(id, Some(CounterKind::PlusOne), 1);
            *self
                .obj_mut(id)
                .counters
                .entry(CounterKind::PlusOne)
                .or_insert(0) += n;
        }
        let prev = self.event_object_ctx.replace(id);
        self.scan_triggers_pub(|st, src, ev| match ev {
            crate::script::TriggerEvent::Kw(KwTrigger::TurnedFaceUp(sel)) => {
                st.matches(sel, st.obj(src).controller, Some(src), id)
            }
            _ => false,
        });
        self.event_object_ctx = prev;
    }

    /// Transform (or flip) a permanent: the same object with its other face up (rule 712.18).
    pub fn kx_set_state(&mut self, id: ObjectId, flip: bool) {
        let Some(o) = self.try_obj(id) else {
            return;
        };
        if o.zone != Zone::Battlefield || self.is_face_down(id) {
            return;
        }
        let d = &self.defs[o.def as usize];
        let ok = match d.layout {
            mtg_cards::Layout::Transform => !flip,
            mtg_cards::Layout::Flip => flip && o.face == 0,
            _ => false,
        };
        if !ok || d.faces.len() < 2 {
            return;
        }
        let nf = if o.face == 0 { 1 } else { 0 };
        self.obj_mut(id).face = nf;
        self.bf_version += 1;
        if !flip {
            let prev = self.event_object_ctx.replace(id);
            self.scan_triggers_pub(|st, src, ev| match ev {
                crate::script::TriggerEvent::Kw(KwTrigger::Transformed(sel)) => {
                    st.matches(sel, st.obj(src).controller, Some(src), id)
                }
                _ => false,
            });
            self.event_object_ctx = prev;
        }
    }

    /// Before the first turn: opening-hand cards that begin the game on the battlefield
    /// (always done).
    pub(crate) fn kx_opening_hands(&mut self) {
        for p in self.seats.clone() {
            let cards: Vec<ObjectId> = self
                .hand(p)
                .iter()
                .copied()
                .filter(|&c| self.face_of(c).kx.opening_hand_battlefield)
                .collect();
            for c in cards {
                let n = self.move_to(c, Zone::Battlefield, false);
                self.enter_battlefield(n, p);
            }
        }
    }

    /// Is permanent `id` protected from source `src` (protection keywords for colors, and the
    /// selector protections of this module)?
    pub fn kx_protected(&self, id: ObjectId, src: Option<ObjectId>) -> bool {
        let Some(s) = src.filter(|&s| s != id && self.try_obj(s).is_some()) else {
            return false;
        };
        if self
            .try_obj(id)
            .map(|o| o.zone != Zone::Battlefield)
            .unwrap_or(true)
        {
            return false;
        }
        let f = self.face_of(id);
        let kw = self.chars(id).keywords;
        if crate::behavior::Keyword::protected_from(kw, self.chars(s).colors) {
            return true;
        }
        let ctrl = self.obj(id).controller;
        f.kx.protections
            .iter()
            .any(|sel| self.matches(sel, ctrl, Some(id), s))
    }

    /// A source dealt damage to an object (for "a creature dealt damage this way").
    pub(crate) fn kx_note_damage(&mut self, src: ObjectId, o: ObjectId) {
        let turn = self.turn.number;
        self.kx.damaged.retain(|d| d.2 == turn);
        if !self.kx.damaged.iter().any(|d| d.0 == src && d.1 == o) {
            self.kx.damaged.push((src, o, turn));
        }
    }

    /// "Put it ... instead of into a graveyard": the replacing zone, if any applies.
    fn kx_grave_replace(&self, id: ObjectId, from: Zone, owner: PlayerId) -> Option<Zone> {
        let dest = |g: &GraveReplace| -> Option<Zone> {
            if g.from_battlefield && from != Zone::Battlefield {
                return None;
            }
            Some(match g.to.as_str() {
                "exile" => Zone::Exile,
                "hand" => Zone::Hand(owner),
                _ => Zone::Library(owner),
            })
        };
        if !self.is_face_down(id) {
            if let Some(g) = &self.face_of(id).kx.self_grave_replace {
                if let Some(z) = dest(g) {
                    return Some(z);
                }
            }
        }
        for s in self.static_sources() {
            for st in &self.face_of(s).statics {
                if let StaticDef::Kw(KwStatic::GraveReplace { filter, replace }) = st {
                    if self.matches(filter, self.obj(s).controller, Some(s), id) {
                        if let Some(z) = dest(replace) {
                            return Some(z);
                        }
                    }
                }
            }
        }
        None
    }

    /// Replacement effects on a zone change: the zone the object actually goes to.
    pub(crate) fn kx_redirect(&self, id: ObjectId, to: Zone) -> Zone {
        let Some(o) = self.try_obj(id) else {
            return to;
        };
        if let Zone::Graveyard(owner) = to {
            if let Some(z) = self.kx_grave_replace(id, o.zone, owner) {
                return z;
            }
        }
        if o.zone == Zone::Battlefield
            && matches!(to, Zone::Graveyard(_))
            && self
                .kx
                .exile_if_dies
                .iter()
                .any(|e| e.0 == id && e.1 == self.turn.number)
        {
            return Zone::Exile;
        }
        to
    }

    /// Additional cost increases for casting `card` (face `face`) by player `p`.
    pub(crate) fn kx_spell_tax(&self, p: PlayerId, card: ObjectId, face: u8) -> ManaCost {
        let mut tax = ManaCost::generic(0);
        for s in self.static_sources() {
            let ctrl = self.obj(s).controller;
            for st in &self.face_of(s).statics {
                let StaticDef::Kw(KwStatic::RaiseCost {
                    filter,
                    caster,
                    cost,
                    your_turn,
                }) = st
                else {
                    continue;
                };
                let who_ok = match caster {
                    Who::Any => true,
                    Who::You => p == ctrl,
                    Who::Opponents => p != ctrl,
                };
                if !who_ok || (*your_turn && self.turn.active != ctrl) {
                    continue;
                }
                if self.matches_card_face(filter, s, card, face) {
                    tax = tax.plus(cost);
                }
            }
        }
        let f = &self.def_of(card).faces[face as usize];
        for (n, cond) in &f.kx.self_tax {
            if cond
                .as_ref()
                .map(|c| self.condition_holds(c, p, None))
                .unwrap_or(true)
            {
                tax = tax.plus_generic(*n);
            }
        }
        tax
    }

    /// Counters in computed amounts as a permanent enters (after `enter_battlefield`'s own).
    pub(crate) fn kx_enter(&mut self, id: ObjectId, controller: PlayerId) {
        let list = self.face_of(id).kx.etb_counters.clone();
        for (name, a) in list {
            let n = self.eval_amount(&a, controller, Some(id));
            if n > 0 {
                let kind = CounterKind::named(&name);
                let n = self.modified_quantity(id, Some(kind), n);
                *self.obj_mut(id).counters.entry(kind).or_insert(0) += n;
            }
        }
    }

    /// Execute an effect of this module.
    pub(crate) fn exec_kw(&mut self, e: KwEffect, r: &mut Resolution) {
        match e {
            KwEffect::ExileIfDies {
                what,
                damaged_only,
                creature_only,
            } => {
                let turn = self.turn.number;
                for o in self.objects_of(&what, r) {
                    let Some(ob) = self.try_obj(o) else {
                        continue;
                    };
                    if ob.zone != Zone::Battlefield
                        || (creature_only && !self.is_creature(o))
                        || (damaged_only
                            && !self
                                .kx
                                .damaged
                                .iter()
                                .any(|d| d.0 == r.source && d.1 == o && d.2 == turn))
                    {
                        continue;
                    }
                    self.kx.exile_if_dies.retain(|x| x.1 == turn);
                    if !self.kx.exile_if_dies.contains(&(o, turn)) {
                        self.kx.exile_if_dies.push((o, turn));
                    }
                }
            }
            KwEffect::TurnFaceUp => {
                if self.try_obj(r.source).is_some() {
                    self.kx_turn_face_up(r.source);
                }
            }
            KwEffect::SetState { flip } => self.kx_set_state(r.source, flip),
            KwEffect::CumulativeUpkeep { cost } => {
                let here = self
                    .try_obj(r.source)
                    .map(|o| o.zone == Zone::Battlefield)
                    .unwrap_or(false);
                if here {
                    let age = CounterKind::named("AGE");
                    let n = self.modified_quantity(r.source, Some(age), 1);
                    let c = self.obj_mut(r.source).counters.entry(age).or_insert(0);
                    *c += n;
                    let k = (*c).clamp(0, 50) as u32;
                    let mut total = ManaCost::generic(0);
                    for _ in 0..k {
                        total = total.plus(&cost);
                    }
                    r.queue.push((
                        crate::script::Effect::Unless {
                            payer: crate::script::PlayerRef::You,
                            cost: total,
                            effects: vec![crate::script::Effect::SacrificeObj {
                                what: ObjRef::This,
                            }],
                        },
                        None,
                    ));
                }
            }
            KwEffect::EnterTransformed { what } => {
                for o in self.objects_of(&what, r) {
                    if self.try_obj(o).is_some() && !self.kx.enter_transformed.contains(&o) {
                        self.kx.enter_transformed.push(o);
                    }
                }
            }
        }
    }
}
