//! State-based actions (rule 704). All applicable actions are performed simultaneously, then
//! checked again; choices (legend rule, commander zone) become pending decisions.
use crate::behavior::Keyword;
use crate::events::EventKind;
use crate::state::*;
use mtg_cards::{CardType, Supertype};
use std::collections::BTreeMap;

impl GameState {
    /// Perform one round of state-based actions. Returns true if anything happened.
    pub(crate) fn state_based_actions(&mut self) -> bool {
        let mut acted = false;
        // 714.4: a saga with lore counters >= its final chapter and no chapter ability on the stack
        // or waiting to be put there is sacrificed.
        let sagas: Vec<ObjectId> = self
            .zones
            .battlefield
            .iter()
            .copied()
            .filter(|&id| {
                let n = self.face_of(id).saga_chapters as i32;
                n > 0
                    && *self
                        .obj(id)
                        .counters
                        .get(&CounterKind::named("LORE"))
                        .unwrap_or(&0)
                        >= n
                    && !self.pending_triggers.iter().any(|t| t.source == id)
                    && !self
                        .zones
                        .stack
                        .iter()
                        .any(|s| matches!(s, StackItem::Ability(a) if a.source == id))
            })
            .collect();
        for s in sagas {
            let owner = self.obj(s).owner;
            self.move_to(s, Zone::Graveyard(owner), false);
            acted = true;
        }
        // 704.5a-c, 903.10a: player losses.
        let mut losers = vec![];
        for p in self.seats.clone() {
            let pl = self.player(p);
            if pl.lost {
                continue;
            }
            let reason = if pl.life <= 0 {
                Some("life total 0 or less".to_string())
            } else if pl.drew_from_empty {
                Some("drew from an empty library".to_string())
            } else if pl.poison >= 10 {
                Some("10 or more poison counters".to_string())
            } else {
                pl.commander_damage
                    .iter()
                    .find(|(_, &d)| d >= 21)
                    .map(|((owner, idx), d)| {
                        let name = self
                            .player(*owner)
                            .commander_defs
                            .get(*idx as usize)
                            .map(|&di| self.defs[di as usize].name.clone())
                            .unwrap_or_default();
                        format!("{d} combat damage from commander {name}")
                    })
            };
            if let Some(r) = reason {
                losers.push((p, r));
            }
        }
        for (p, r) in losers {
            self.emit(EventKind::Sba {
                action: format!("player {} loses: {r}", p),
                object: None,
            });
            self.lose(p, &r);
            acted = true;
        }
        if acted {
            self.check_game_over();
            return true;
        }
        // Permanents.
        let mut to_graveyard: Vec<(ObjectId, &'static str)> = vec![];
        let mut unattach: Vec<ObjectId> = vec![];
        let mut counter_fix: Vec<(ObjectId, i32)> = vec![];
        for &id in &self.zones.battlefield {
            let o = self.obj(id);
            let f = self.face_of(id);
            let tl = &f.type_line;
            if self.is_creature(id) {
                let ch = self.chars(id);
                if ch.toughness <= 0 {
                    to_graveyard.push((id, "toughness 0 or less"));
                    continue;
                }
                if !ch.keywords.has(Keyword::Indestructible)
                    && (o.damage >= ch.toughness
                        || (o.deathtouch_damaged && o.damage > 0)
                        || o.deathtouch_damaged)
                {
                    to_graveyard.push((id, "lethal damage"));
                    continue;
                }
            }
            if tl.has(CardType::Planeswalker)
                && *o.counters.get(&CounterKind::Loyalty).unwrap_or(&0) <= 0
            {
                to_graveyard.push((id, "planeswalker with 0 loyalty"));
                continue;
            }
            if tl.has(CardType::Battle) && *o.counters.get(&CounterKind::Defense).unwrap_or(&0) <= 0
            {
                to_graveyard.push((id, "battle with 0 defense"));
                continue;
            }
            if tl.has_sub("Aura") {
                let ok = o
                    .attached_to
                    .and_then(|t| self.try_obj(t))
                    .map(|t| t.zone == Zone::Battlefield)
                    .unwrap_or(false);
                if !ok {
                    to_graveyard.push((id, "aura not attached"));
                    continue;
                }
            }
            if tl.has_sub("Equipment") {
                if let Some(t) = o.attached_to {
                    let ok = self
                        .try_obj(t)
                        .map(|t_o| t_o.zone == Zone::Battlefield && self.is_creature(t))
                        .unwrap_or(false);
                    if !ok {
                        unattach.push(id);
                    }
                }
            }
            let plus = *o.counters.get(&CounterKind::PlusOne).unwrap_or(&0);
            let minus = *o.counters.get(&CounterKind::MinusOne).unwrap_or(&0);
            if plus > 0 && minus > 0 {
                counter_fix.push((id, plus.min(minus)));
            }
        }
        for id in unattach {
            self.obj_mut(id).attached_to = None;
            self.emit(EventKind::Unattach { attachment: id });
            acted = true;
        }
        for (id, n) in counter_fix {
            let o = self.obj_mut(id);
            *o.counters.get_mut(&CounterKind::PlusOne).unwrap() -= n;
            *o.counters.get_mut(&CounterKind::MinusOne).unwrap() -= n;
            acted = true;
        }
        for (id, why) in to_graveyard {
            if self.try_obj(id).is_none() {
                continue;
            }
            if why == "lethal damage" && self.try_regenerate(id) {
                acted = true;
                continue;
            }
            let owner = self.obj(id).owner;
            self.emit(EventKind::Sba {
                action: why.into(),
                object: Some(id),
            });
            self.move_to(id, Zone::Graveyard(owner), false);
            acted = true;
        }
        // 704.5d: tokens outside the battlefield cease to exist.
        let gone: Vec<ObjectId> = self
            .objects
            .values()
            .filter(|o| {
                o.is_token
                    && o.zone != Zone::Battlefield
                    && o.zone != Zone::Stack
                    && o.zone != Zone::Removed
            })
            .map(|o| o.id)
            .collect();
        for id in gone {
            let z = self.obj(id).zone;
            match z {
                Zone::Graveyard(p) => self.zones.graveyard[p as usize].retain(|&x| x != id),
                Zone::Hand(p) => self.zones.hand[p as usize].retain(|&x| x != id),
                Zone::Library(p) => self.zones.library[p as usize].retain(|&x| x != id),
                Zone::Exile => self.zones.exile.retain(|&x| x != id),
                Zone::Command => self.zones.command.retain(|&x| x != id),
                _ => {}
            }
            self.objects.remove(&id);
            acted = true;
        }
        if acted {
            return true;
        }
        // 704.5j legend rule.
        let mut groups: BTreeMap<(PlayerId, String), Vec<ObjectId>> = BTreeMap::new();
        for &id in &self.zones.battlefield {
            let f = self.face_of(id);
            if f.type_line.has_super(Supertype::Legendary) && !self.obj(id).nonlegendary {
                groups
                    .entry((self.obj(id).controller, f.name.clone()))
                    .or_default()
                    .push(id);
            }
        }
        if let Some(((p, _), c)) = groups.into_iter().find(|(_, v)| v.len() > 1) {
            self.pending = Pending::LegendRule {
                player: p,
                candidates: c,
            };
            return true;
        }
        // 903.9a: commander in graveyard or exile may be put into the command zone.
        let mut cands: Vec<ObjectId> = vec![];
        for p in 0..self.players.len() {
            cands.extend(self.zones.graveyard[p].iter().copied());
        }
        cands.extend(self.zones.exile.iter().copied());
        for id in cands {
            let o = self.obj(id);
            if let Some((owner, _)) = o.commander {
                if !self.declined_commander_moves.contains(&id) && self.alive(owner) {
                    self.pending = Pending::CommanderToCommandZone {
                        player: owner,
                        object: id,
                    };
                    return true;
                }
            }
        }
        false
    }
}
