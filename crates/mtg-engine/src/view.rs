//! Information-set views, snapshots, hashing and explanations.
use crate::behavior::CardDef;
use crate::state::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectView {
    pub id: ObjectId,
    pub def: DefIdx,
    pub name: String,
    pub owner: PlayerId,
    pub controller: PlayerId,
    pub zone: Zone,
    pub tapped: bool,
    pub power: i32,
    pub toughness: i32,
    pub damage: i32,
    pub attached_to: Option<ObjectId>,
    pub summoning_sick: bool,
    pub is_commander: bool,
    /// Activated abilities granted by other permanents (after the card's own).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub granted_abilities: Vec<crate::behavior::ActivatedDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerView {
    pub id: PlayerId,
    pub name: String,
    pub kind: PlayerKind,
    pub life: i32,
    pub poison: u32,
    pub hand_size: usize,
    pub library_size: usize,
    pub lost: bool,
    pub commander_damage_taken: Vec<((PlayerId, u8), i32)>,
    pub commander_tax: Vec<u32>,
    pub lands_played: u32,
    pub land_plays_allowed: u32,
    pub turns_taken: u32,
}

/// What one player can see. Opponents' hands and all library orders are hidden.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InfoSetView {
    pub me: PlayerId,
    pub turn: u32,
    pub step: Step,
    pub active: PlayerId,
    pub players: Vec<PlayerView>,
    pub my_hand: Vec<ObjectView>,
    pub battlefield: Vec<ObjectView>,
    pub graveyards: Vec<Vec<ObjectView>>,
    pub exile: Vec<ObjectView>,
    pub command: Vec<ObjectView>,
    pub stack: Vec<ObjectView>,
    pub pending: Pending,
    pub combat: Option<Combat>,
    /// Objects the player may see because a pending choice offers them (e.g. cards found in a search).
    pub choice_objects: Vec<ObjectView>,
    /// Untapped mana units available to this player right now.
    pub mana_available: u32,
}

impl GameState {
    fn object_view(&self, id: ObjectId) -> ObjectView {
        let o = self.obj(id);
        let c = self.chars(id);
        ObjectView {
            id,
            def: o.def,
            name: c.name,
            owner: o.owner,
            controller: o.controller,
            zone: o.zone,
            tapped: o.tapped,
            power: c.power,
            toughness: c.toughness,
            damage: o.damage,
            attached_to: o.attached_to,
            summoning_sick: o.zone == Zone::Battlefield && self.summoning_sick(id),
            is_commander: o.commander.is_some(),
            granted_abilities: if o.zone == Zone::Battlefield {
                let own = self.face_of(id).activated.len();
                self.activated_of(id).into_iter().skip(own).collect()
            } else {
                vec![]
            },
        }
    }

    pub fn view_for(&self, me: PlayerId) -> InfoSetView {
        InfoSetView {
            me,
            turn: self.turn.number,
            step: self.turn.step,
            active: self.turn.active,
            players: self
                .players
                .iter()
                .map(|p| PlayerView {
                    id: p.id,
                    name: p.name.clone(),
                    kind: p.kind,
                    life: p.life,
                    poison: p.poison,
                    hand_size: self.zones.hand[p.id as usize].len(),
                    library_size: self.zones.library[p.id as usize].len(),
                    lost: p.lost,
                    commander_damage_taken: p
                        .commander_damage
                        .iter()
                        .map(|(k, v)| (*k, *v))
                        .collect(),
                    commander_tax: p.commander_casts.iter().map(|c| 2 * c).collect(),
                    lands_played: p.lands_played,
                    land_plays_allowed: self.land_plays_allowed(p.id),
                    turns_taken: p.turns_taken,
                })
                .collect(),
            my_hand: self.zones.hand[me as usize]
                .iter()
                .map(|&id| self.object_view(id))
                .collect(),
            battlefield: self
                .zones
                .battlefield
                .iter()
                .map(|&id| self.object_view(id))
                .collect(),
            graveyards: self
                .zones
                .graveyard
                .iter()
                .map(|g| g.iter().map(|&id| self.object_view(id)).collect())
                .collect(),
            exile: self
                .zones
                .exile
                .iter()
                .map(|&id| self.object_view(id))
                .collect(),
            command: self
                .zones
                .command
                .iter()
                .map(|&id| self.object_view(id))
                .collect(),
            stack: self
                .stack_objects()
                .map(|id| self.object_view(id))
                .collect(),
            pending: if self.pending.player() == Some(me) {
                self.pending.clone()
            } else {
                Pending::None
            },
            combat: self.combat.clone(),
            choice_objects: match &self.pending {
                Pending::Choose {
                    player, options, ..
                } if *player == me => options
                    .iter()
                    .filter(|&&id| self.try_obj(id).is_some())
                    .map(|&id| self.object_view(id))
                    .collect(),
                Pending::CastFree {
                    player, options, ..
                } if *player == me => {
                    let mut ids: Vec<ObjectId> = options.iter().map(|o| o.card).collect();
                    ids.dedup();
                    ids.into_iter()
                        .filter(|&id| self.try_obj(id).is_some())
                        .map(|id| self.object_view(id))
                        .collect()
                }
                _ => vec![],
            },
            mana_available: if self.alive(me) {
                self.mana_available(me)
            } else {
                0
            },
        }
    }

    /// Serialize the full state (excluding the event buffer) to JSON.
    pub fn snapshot(&self) -> String {
        serde_json::to_string(self).expect("state serializes")
    }

    /// Restore a snapshot. `defs` must be the definition set the snapshot was created with.
    pub fn restore(json: &str, defs: Arc<Vec<CardDef>>) -> Result<GameState, String> {
        let mut st: GameState = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let saved_tokens = std::mem::take(&mut st.token_defs);
        st.defs = defs;
        // Token definitions are derived from the card definitions; rebuild them.
        st.register_tokens();
        let ids: Vec<String> = st.defs.iter().map(|d| d.oracle_id.clone()).collect();
        if ids != st.def_ids || st.token_defs != saved_tokens {
            return Err("card definitions do not match the snapshot".into());
        }
        Ok(st)
    }

    /// Stable hash of the game state (hex, 16 chars).
    pub fn state_hash(&self) -> String {
        let mut h = Sha256::new();
        h.update(self.snapshot().as_bytes());
        mtg_cards::scryfall::hex16(&h.finalize())
    }

    /// Plain-text explanation of an object's characteristics.
    pub fn explain(&self, id: ObjectId) -> String {
        let Some(o) = self.try_obj(id) else {
            return format!("{id} does not exist (it may have changed zones)");
        };
        let d = &self.defs[o.def as usize];
        let f = self.face_of(id);
        let c = self.chars(id);
        let mut s = format!(
            "{} {} in {:?}, owner {}, controller {}\n",
            d.name, id, o.zone, o.owner, o.controller
        );
        s.push_str(&format!(
            "  base {}/{} -> effective {}/{}\n",
            f.power.unwrap_or(0),
            f.toughness.unwrap_or(0),
            c.power,
            c.toughness
        ));
        for (k, v) in &o.counters {
            s.push_str(&format!("  counters {k:?} x{v}\n"));
        }
        for &src in &self.zones.battlefield {
            for st in &self.face_of(src).statics {
                if let crate::behavior::StaticDef::Attached {
                    power, toughness, ..
                } = st
                {
                    if self.obj(src).attached_to == Some(id) {
                        s.push_str(&format!(
                            "  {:+}/{:+} from {} (attached)\n",
                            power,
                            toughness,
                            self.name(src)
                        ));
                    }
                }
            }
        }
        let kws: Vec<String> = c.keywords.iter().map(|k| format!("{k:?}")).collect();
        if !kws.is_empty() {
            s.push_str(&format!("  keywords: {}\n", kws.join(", ")));
        }
        s.push_str(&format!("  fidelity tier {:?}", d.tier));
        if !d.notes.is_empty() {
            s.push_str(&format!(" ({})", d.notes.join("; ")));
        }
        s.push('\n');
        s
    }
}
