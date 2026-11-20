//! Legal-state invariants checked by tests and (optionally) after every action.
use crate::behavior::Keyword;
use crate::state::*;
use mtg_cards::Supertype;
use std::collections::{BTreeMap, BTreeSet};

impl GameState {
    /// Returns a list of violated invariants (empty if the state is consistent).
    pub fn check_invariants(&self) -> Vec<String> {
        let mut v = vec![];
        // Every object is in exactly one zone list, matching its zone field.
        let mut seen: BTreeMap<ObjectId, Zone> = BTreeMap::new();
        let mut add = |id: ObjectId, z: Zone, v: &mut Vec<String>| {
            if let Some(prev) = seen.insert(id, z) {
                v.push(format!("{id} is in two zones: {prev:?} and {z:?}"));
            }
        };
        for p in 0..self.players.len() {
            for &id in &self.zones.library[p] {
                add(id, Zone::Library(p as u8), &mut v);
            }
            for &id in &self.zones.hand[p] {
                add(id, Zone::Hand(p as u8), &mut v);
            }
            for &id in &self.zones.graveyard[p] {
                add(id, Zone::Graveyard(p as u8), &mut v);
            }
        }
        for &id in &self.zones.battlefield {
            add(id, Zone::Battlefield, &mut v);
        }
        for &id in &self.zones.exile {
            add(id, Zone::Exile, &mut v);
        }
        for &id in &self.zones.command {
            add(id, Zone::Command, &mut v);
        }
        for &id in &self.zones.removed {
            add(id, Zone::Removed, &mut v);
        }
        for id in self.stack_objects() {
            add(id, Zone::Stack, &mut v);
        }
        for (id, o) in &self.objects {
            match seen.get(id) {
                None => v.push(format!(
                    "{id} ({}) has zone {:?} but is in no zone list",
                    self.name(*id),
                    o.zone
                )),
                Some(z) if *z != o.zone => {
                    v.push(format!("{id} zone field {:?} but listed in {z:?}", o.zone))
                }
                _ => {}
            }
            if o.zone.is_hidden() || matches!(o.zone, Zone::Graveyard(_)) {
                let zp = match o.zone {
                    Zone::Library(p) | Zone::Hand(p) | Zone::Graveyard(p) => p,
                    _ => unreachable!(),
                };
                if zp != o.owner {
                    v.push(format!(
                        "{id} is in player {zp}'s {:?} but owned by {}",
                        o.zone, o.owner
                    ));
                }
            }
            if o.zone != Zone::Battlefield && (o.tapped || o.damage != 0 || o.attached_to.is_some())
            {
                v.push(format!(
                    "{id} off the battlefield has battlefield status (tapped/damage/attached)"
                ));
            }
        }
        for id in seen.keys() {
            if !self.objects.contains_key(id) {
                v.push(format!("zone list references missing object {id}"));
            }
        }
        // Card conservation: non-token objects owned by each player equal starting cards.
        for p in &self.players {
            let n = self
                .objects
                .values()
                .filter(|o| o.owner == p.id && !o.is_token)
                .count() as u32;
            if n != p.starting_cards {
                v.push(format!(
                    "player {} owns {} cards, started with {}",
                    p.id, n, p.starting_cards
                ));
            }
            if p.life != self.config.starting_life + p.life_ledger {
                v.push(format!(
                    "player {} life {} inconsistent with ledger {}",
                    p.id, p.life, p.life_ledger
                ));
            }
            let cd: i32 = p.commander_damage.values().sum();
            if cd < 0 {
                v.push(format!("player {} has negative commander damage", p.id));
            }
        }
        // At a priority decision, SBAs must have been applied.
        if let Pending::Priority { player } = self.pending {
            if !self.alive(player) {
                v.push(format!("player {player} has priority but has lost"));
            }
            for p in &self.players {
                if !p.lost
                    && (p.life <= 0
                        || p.poison >= 10
                        || p.drew_from_empty
                        || p.commander_damage.values().any(|&d| d >= 21))
                {
                    v.push(format!(
                        "player {} should have lost (SBA not applied)",
                        p.id
                    ));
                }
            }
            let mut legends: BTreeSet<(PlayerId, String)> = BTreeSet::new();
            for &id in &self.zones.battlefield {
                let f = self.face_of(id);
                let o = self.obj(id);
                if self.is_creature(id) {
                    let c = self.chars(id);
                    if c.toughness <= 0 {
                        v.push(format!(
                            "{id} creature with toughness {} on battlefield at priority",
                            c.toughness
                        ));
                    }
                    if o.damage >= c.toughness
                        && c.toughness > 0
                        && !c.keywords.has(Keyword::Indestructible)
                    {
                        v.push(format!(
                            "{id} creature with lethal damage on battlefield at priority"
                        ));
                    }
                }
                if f.type_line.has_super(Supertype::Legendary)
                    && !o.nonlegendary
                    && !legends.insert((o.controller, f.name.clone()))
                {
                    v.push(format!(
                        "two legendary permanents named {} under player {}",
                        f.name, o.controller
                    ));
                }
            }
            // After the untap step, the active player's permanents untapped unless they don't untap
            // (checked in tests by step-specific assertions).
        }
        // Mana pools are empty at the start of each step (pools are emptied between steps).
        if self.flow == Flow::StepStart {
            for p in &self.players {
                if !p.pool.is_empty() {
                    v.push(format!("player {} mana pool not empty at step start", p.id));
                }
            }
        }
        v
    }
}
