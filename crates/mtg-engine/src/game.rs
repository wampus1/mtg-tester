//! Game setup, the turn/step/priority state machine, zone changes and life.
use crate::behavior::{CardDef, Keyword};
use crate::events::{Event, EventKind};
use crate::rng::RngStreams;
use crate::state::*;
use std::collections::BTreeMap;
use std::sync::Arc;

pub const ENGINE_VERSION: &str = concat!("engine-", env!("CARGO_PKG_VERSION"));

impl GameState {
    pub fn new(config: GameConfig, defs: Arc<Vec<CardDef>>, setups: Vec<PlayerSetup>) -> GameState {
        let n = setups.len();
        assert!((1..=8).contains(&n), "1 to 8 players supported");
        let mut st = GameState {
            def_ids: defs.iter().map(|d| d.oracle_id.clone()).collect(),
            defs,
            players: vec![],
            seats: (0..n as u8).collect(),
            objects: BTreeMap::new(),
            next_id: 1,
            next_timestamp: 1,
            zone_log: vec![],
            zones: Zones {
                library: vec![vec![]; n],
                hand: vec![vec![]; n],
                graveyard: vec![vec![]; n],
                ..Default::default()
            },
            turn: TurnState {
                number: 0,
                active: 0,
                step: Step::Untap,
                priority: 0,
                passes: 0,
                actions_this_turn: 0,
            },
            combat: None,
            pending: Pending::None,
            flow: Flow::Mulligans,
            rng: RngStreams::new(config.seed),
            events: vec![],
            event_seq: 0,
            result: None,
            total_actions: 0,
            action_log: vec![],
            warnings: vec![],
            declined_commander_moves: vec![],
            resolving: None,
            pending_triggers: vec![],
            eot_pumps: vec![],
            eot_debuffs: vec![],
            eot_copies: vec![],
            animations: vec![],
            temp_effects: vec![],
            at_end_step: vec![],
            linked_exiles: vec![],
            day: None,
            spells_last_turn_total: 0,
            spells_last_turn_max: 0,
            chosen_cards: BTreeMap::new(),
            control_until_eot: vec![],
            delayed: vec![],
            trigger_uses: vec![],
            prevention: vec![],
            delayed_fired: vec![],
            next_previous: vec![],
            playable_exile: vec![],
            token_defs: BTreeMap::new(),
            bf_version: 0,
            static_cache: Default::default(),
            restrict_cache: Default::default(),
            kx: Default::default(),
            temp_remembered: std::cell::Cell::new(usize::MAX),
            event_object_ctx: None,
            event_amount_ctx: None,
            x_ctx: Default::default(),
            convoke_ctx: Default::default(),
            token_pt_ctx: None,
            config,
        };
        st.register_tokens();
        st.def_ids = st.defs.iter().map(|d| d.oracle_id.clone()).collect();
        if st.config.randomize_seats {
            let mut seats = st.seats.clone();
            st.rng.shuffle("seating", &mut seats);
            st.seats = seats;
        }
        for (i, s) in setups.iter().enumerate() {
            let p = i as PlayerId;
            let identity = s.commanders.iter().fold(mtg_cards::Colors::NONE, |a, &d| {
                a.union(st.defs[d as usize].color_identity)
            });
            st.players.push(Player {
                id: p,
                name: s.name.clone(),
                kind: s.kind,
                life: st.config.starting_life,
                poison: 0,
                counters: Default::default(),
                pool: Default::default(),
                lands_played: 0,
                land_plays_allowed: 1,
                lost: false,
                loss_reason: None,
                commander_damage: BTreeMap::new(),
                commander_casts: vec![0; s.commanders.len()],
                commander_defs: s.commanders.clone(),
                commander_identity: identity,
                drew_from_empty: false,
                mulligans: 0,
                kept: s.kind == PlayerKind::Dummy,
                max_hand_size: 7,
                turns_taken: 0,
                cards_drawn_this_turn: 0,
                life_gained_this_turn: 0,
                spells_cast_this_turn: 0,
                attackers_this_turn: 0,
                speed: 0,
                speed_turn: 0,
                life_lost_this_turn: 0,
                starting_cards: (s.commanders.len() + s.library.len()) as u32,
                life_ledger: 0,
            });
            for (ci, &d) in s.commanders.iter().enumerate() {
                let id = st.create_object(d, p, Zone::Command);
                st.obj_mut(id).commander = Some((p, ci as u8));
                st.zones.command.push(id);
            }
            for &d in &s.library {
                let id = st.create_object(d, p, Zone::Library(p));
                st.zones.library[i].push(id);
            }
        }
        let seats = st.seats.clone();
        st.emit(EventKind::GameStart {
            seed: st.config.seed,
            seats: seats.clone(),
        });
        for &p in &seats {
            if st.player(p).kind == PlayerKind::Active {
                st.shuffle_library(p);
                st.draw(p, 7);
            }
        }
        st.turn.active = st.first_active_seat().unwrap_or(0);
        st.next_mulligan_decision();
        st.advance();
        st
    }

    fn first_active_seat(&self) -> Option<PlayerId> {
        self.seats
            .iter()
            .copied()
            .find(|&p| self.player(p).kind == PlayerKind::Active)
    }

    pub(crate) fn create_object(&mut self, def: DefIdx, owner: PlayerId, zone: Zone) -> ObjectId {
        let id = ObjectId(self.next_id);
        self.next_id += 1;
        let ts = self.new_timestamp();
        if zone == Zone::Battlefield {
            self.bf_version += 1;
        }
        let is_token = self.defs[def as usize].is_token;
        self.objects.insert(
            id,
            GameObject {
                id,
                def,
                face: 0,
                owner,
                controller: owner,
                zone,
                tapped: false,
                controlled_since: 0,
                damage: 0,
                deathtouch_damaged: false,
                counters: BTreeMap::new(),
                attached_to: None,
                timestamp: ts,
                is_token,
                commander: None,
                x: 0,
                targets: vec![],
                cast_from: None,
                mode: 0,
                loyalty_turn: 0,
                ability_uses: vec![],
                regen_shields: 0,
                nonlegendary: false,
                kicked: false,
                kick_times: 0,
                sac_lki: vec![],
                base_pt: None,
                madness_window: false,
                printed_def: None,
                copy_mods: None,
                mana_spent: 0,
                colors_spent: 0,
                monstrous: false,
                saddled_turn: 0,
                skip_next_untap: false,
                echo_done: false,
                was_cast: false,
                chosen_type: None,
                chosen_color: None,
                alt: 0,
                effect_cast: 0,
                entered_turn: 0,
            },
        );
        id
    }

    /// Test helper: create an object directly in a zone (caller must insert it into the zone list).
    pub fn create_object_for_test(&mut self, def: DefIdx, owner: PlayerId, zone: Zone) -> ObjectId {
        self.create_object(def, owner, zone)
    }

    pub(crate) fn new_timestamp(&mut self) -> u64 {
        let t = self.next_timestamp;
        self.next_timestamp += 1;
        t
    }

    pub(crate) fn emit(&mut self, kind: EventKind) {
        self.event_seq += 1;
        if self.config.record_events
            || matches!(
                kind,
                EventKind::GameOver { .. }
                    | EventKind::CapHit { .. }
                    | EventKind::PlayerLost { .. }
            )
        {
            self.events.push(Event {
                seq: self.event_seq,
                turn: self.turn.number,
                step: self.turn.step,
                kind,
            });
        }
    }

    // ---------- scripted opponent actions ----------

    /// Use a regeneration shield instead of being destroyed (rule 701.19): tap, remove all damage,
    /// remove from combat. Returns true if a shield was used.
    pub(crate) fn try_regenerate(&mut self, id: ObjectId) -> bool {
        if self.obj(id).regen_shields == 0 {
            return false;
        }
        let o = self.obj_mut(id);
        o.regen_shields -= 1;
        o.tapped = true;
        o.damage = 0;
        o.deathtouch_damaged = false;
        if let Some(c) = self.combat.as_mut() {
            c.attackers.retain(|a| a.id != id);
            c.blocks.remove(&id);
            for a in c.attackers.iter_mut() {
                a.blockers.retain(|b| *b != id);
            }
        }
        self.emit(EventKind::Sba {
            action: "regenerated".into(),
            object: Some(id),
        });
        true
    }

    /// Remove a permanent on behalf of a scripted opponent model (destroy or exile). Indestructible
    /// permanents survive destroy. Returns true if it left the battlefield.
    pub fn external_remove(&mut self, actor: PlayerId, id: ObjectId, exile: bool) -> bool {
        let Some(o) = self.try_obj(id) else {
            return false;
        };
        if o.zone != Zone::Battlefield {
            return false;
        }
        let owner = o.owner;
        if !exile
            && (self.has_kw(id, crate::behavior::Keyword::Indestructible)
                || self.try_regenerate(id))
        {
            return false;
        }
        let name = self.name(id);
        self.emit(EventKind::External {
            actor,
            action: if exile {
                "exile".into()
            } else {
                "destroy".into()
            },
            target: name,
        });
        self.move_to(
            id,
            if exile {
                Zone::Exile
            } else {
                Zone::Graveyard(owner)
            },
            false,
        );
        true
    }

    /// Counter a spell on the stack on behalf of a scripted opponent model.
    pub fn external_counter(&mut self, actor: PlayerId, spell: ObjectId) -> bool {
        let Some(o) = self.try_obj(spell) else {
            return false;
        };
        if o.zone != Zone::Stack || self.face_of(spell).cant_be_countered {
            return false;
        }
        let name = self.name(spell);
        self.emit(EventKind::External {
            actor,
            action: "counter".into(),
            target: name,
        });
        let z = self.spell_exit_zone(spell);
        self.move_to(spell, z, false);
        true
    }

    /// A scripted opponent chump-blocks an attacker: it deals no combat damage this combat
    /// (modeled by removing it from combat; the blocker itself is abstract).
    pub fn external_chump(&mut self, actor: PlayerId, attacker: ObjectId) -> bool {
        let Some(c) = self.combat.as_mut() else {
            return false;
        };
        let Some(pos) = c
            .attackers
            .iter()
            .position(|a| a.id == attacker && !a.blocked)
        else {
            return false;
        };
        c.attackers.remove(pos);
        let name = self.name(attacker);
        self.emit(EventKind::External {
            actor,
            action: "chump block".into(),
            target: name,
        });
        true
    }

    /// Life loss caused by a scripted opponent model (its creatures' attacks, drain, etc.).
    pub fn external_life_loss(&mut self, actor: PlayerId, player: PlayerId, n: i32) {
        let name = self.player(player).name.clone();
        self.emit(EventKind::External {
            actor,
            action: format!("deal {n}"),
            target: name,
        });
        self.change_life(player, -n, "opponent pressure");
    }

    /// After external actions at a priority decision, re-check state-based actions and triggers
    /// and re-offer priority.
    pub fn resettle(&mut self) {
        if matches!(self.pending, Pending::Priority { .. }) {
            self.pending = Pending::None;
            self.flow = Flow::Priority;
            self.turn.passes = 0;
            self.advance();
        }
    }

    /// Record a pilot's reasoning for its next decision (only when events are recorded).
    pub fn annotate(&mut self, player: PlayerId, reason: String) {
        if self.config.record_events {
            self.emit(EventKind::PilotReason { player, reason });
        }
    }

    pub(crate) fn warn(&mut self, msg: String) {
        if !self.warnings.contains(&msg) {
            self.warnings.push(msg.clone());
            self.emit(EventKind::Warning { message: msg });
        }
    }

    pub fn shuffle_library(&mut self, p: PlayerId) {
        let mut lib = std::mem::take(&mut self.zones.library[p as usize]);
        self.rng.shuffle(&format!("shuffle/p{p}"), &mut lib);
        self.zones.library[p as usize] = lib;
        self.emit(EventKind::Shuffle { player: p });
    }

    pub fn draw(&mut self, p: PlayerId, n: u32) {
        for _ in 0..n {
            if self.zones.library[p as usize].is_empty() {
                self.player_mut(p).drew_from_empty = true;
                self.emit(EventKind::DrawFromEmpty { player: p });
                continue;
            }
            let top = self.zones.library[p as usize][0];
            let new = self.move_to(top, Zone::Hand(p), false);
            self.player_mut(p).cards_drawn_this_turn += 1;
            self.on_draw(p);
            if self.config.record_events {
                let name = self.name(new);
                self.emit(EventKind::Draw {
                    player: p,
                    card: new,
                    name,
                });
            }
        }
    }

    fn zone_list(&mut self, z: Zone) -> Option<&mut Vec<ObjectId>> {
        Some(match z {
            Zone::Library(p) => &mut self.zones.library[p as usize],
            Zone::Hand(p) => &mut self.zones.hand[p as usize],
            Zone::Graveyard(p) => &mut self.zones.graveyard[p as usize],
            Zone::Battlefield => &mut self.zones.battlefield,
            Zone::Exile => &mut self.zones.exile,
            Zone::Command => &mut self.zones.command,
            Zone::Removed => &mut self.zones.removed,
            Zone::Stack => return None,
        })
    }

    /// Move an object to another zone. It becomes a new object (rule 400.7); returns the new id.
    /// Library destination: `top` = true puts it on top, otherwise on the bottom.
    pub fn move_to(&mut self, id: ObjectId, to: Zone, top: bool) -> ObjectId {
        let to = {
            let t = self.kx_redirect(id, to);
            if t != to && matches!(t, Zone::Library(_)) {
                if let Zone::Library(p) = t {
                    self.kx.shuffle_after.push(p);
                }
            }
            t
        };
        let old = self.obj(id).clone();
        let from = old.zone;
        if from == Zone::Battlefield || to == Zone::Battlefield {
            self.bf_version += 1;
        }
        // Remove from the old zone.
        if from == Zone::Stack {
            self.zones
                .stack
                .retain(|s| !matches!(s, StackItem::Spell(x) if *x == id));
        } else if let Some(list) = self.zone_list(from) {
            list.retain(|&x| x != id);
        }
        let mut attached_lki: Vec<ObjectId> = vec![];
        if from == Zone::Battlefield {
            // Things attached to it become unattached; it stops being attached.
            let attached: Vec<ObjectId> = self
                .zones
                .battlefield
                .iter()
                .copied()
                .filter(|&x| self.obj(x).attached_to == Some(id))
                .collect();
            attached_lki = attached.clone();
            for a in attached {
                self.obj_mut(a).attached_to = None;
                self.emit(EventKind::Unattach { attachment: a });
            }
            if let Some(c) = self.combat.as_mut() {
                c.attackers.retain(|a| a.id != id);
                for a in c.attackers.iter_mut() {
                    a.blockers.retain(|&b| b != id);
                }
                c.blocks.remove(&id);
            }
        }
        self.zone_log.push(crate::state::ZoneLogEntry {
            def: old.def,
            face: old.face,
            from,
            to,
            controller: old.controller,
            owner: old.owner,
            is_token: old.is_token,
        });
        self.objects.remove(&id);
        self.declined_commander_moves.retain(|&x| x != id);
        self.eot_pumps.retain(|e| e.object != id);
        self.eot_debuffs.retain(|e| e.0 != id);
        self.eot_copies.retain(|e| e.0 != id);
        self.animations.retain(|e| e.object != id);
        // A copy leaves as the card it really is.
        let new = self.create_object(
            old.printed_def.map(|p| p.0).unwrap_or(old.def),
            old.owner,
            to,
        );
        let turn = self.turn.number;
        {
            let o = self.obj_mut(new);
            o.entered_turn = turn;
            o.commander = old.commander;
            o.is_token = old.is_token;
            o.controller = if to == Zone::Stack || to == Zone::Battlefield {
                old.controller
            } else {
                old.owner
            };
        }
        match to {
            Zone::Stack => self.zones.stack.push(StackItem::Spell(new)),
            Zone::Library(p) => {
                if top {
                    self.zones.library[p as usize].insert(0, new);
                } else {
                    self.zones.library[p as usize].push(new);
                }
            }
            z => self.zone_list(z).unwrap().push(new),
        }
        if self.config.record_events {
            let name = self.defs[old.def as usize].name.clone();
            self.emit(EventKind::ZoneChange {
                old: id,
                new,
                name,
                from,
                to,
            });
        }
        self.kx_moved(id, new, from, to);
        if from == Zone::Battlefield && matches!(to, Zone::Graveyard(_)) {
            self.on_dies(&old, new, &attached_lki);
        }
        if from == Zone::Battlefield && to != Zone::Removed {
            self.on_leaves(&old, new, to);
        }
        if from == Zone::Battlefield && self.linked_exiles.iter().any(|l| l.0 == id) {
            // "Until this leaves the battlefield": the exiled cards return.
            let back: Vec<ObjectId> = self
                .linked_exiles
                .iter()
                .filter(|l| l.0 == id)
                .map(|l| l.1)
                .collect();
            self.linked_exiles.retain(|l| l.0 != id);
            for e in back {
                if self
                    .try_obj(e)
                    .map(|o| o.zone == Zone::Exile)
                    .unwrap_or(false)
                {
                    let owner = self.obj(e).owner;
                    let n = self.move_to(e, Zone::Battlefield, false);
                    self.enter_battlefield(n, owner);
                    self.on_enter(n);
                }
            }
        }
        new
    }

    pub fn change_life(&mut self, p: PlayerId, delta: i32, reason: &str) {
        if delta == 0 {
            return;
        }
        // Speed: once each turn, when an opponent loses life during your turn.
        if delta < 0 && p != self.turn.active {
            let a = self.turn.active;
            let turn = self.turn.number;
            let ap = self.player_mut(a);
            if ap.speed > 0 && ap.speed < 4 && ap.speed_turn != turn {
                ap.speed += 1;
                ap.speed_turn = turn;
            }
        }
        let pl = self.player_mut(p);
        pl.life += delta;
        if delta < 0 {
            pl.life_lost_this_turn += (-delta) as u32;
        }
        pl.life_ledger += delta;
        let life = pl.life;
        if delta > 0 && self.turn.number > 0 {
            self.player_mut(p).life_gained_this_turn += delta as u32;
            let prev = self.event_amount_ctx.replace(delta);
            self.on_life_gained(p);
            self.event_amount_ctx = prev;
        }
        self.emit(EventKind::LifeChange {
            player: p,
            delta,
            life,
            reason: reason.into(),
        });
    }

    pub(crate) fn lose(&mut self, p: PlayerId, reason: &str) {
        if self.player(p).lost {
            return;
        }
        let pl = self.player_mut(p);
        pl.lost = true;
        pl.loss_reason = Some(reason.to_string());
        self.emit(EventKind::PlayerLost {
            player: p,
            reason: reason.into(),
        });
        // Rule 800.4a: everything the player owns leaves the game.
        let owned: Vec<ObjectId> = self
            .objects
            .values()
            .filter(|o| o.owner == p && o.zone != Zone::Removed)
            .map(|o| o.id)
            .collect();
        let record = self.config.record_events;
        self.config.record_events = false;
        for id in owned {
            if self.objects.contains_key(&id) {
                self.move_to(id, Zone::Removed, false);
            }
        }
        self.zones
            .stack
            .retain(|s| !matches!(s, StackItem::Ability(a) if a.controller == p));
        self.config.record_events = record;
        if self.turn.active == p && self.result.is_none() {
            // The eliminated player's turn ends immediately (simplification of rule 800.4b).
            self.turn.step = Step::Cleanup;
            self.flow = Flow::StepEnd;
            self.pending = Pending::None;
            self.combat = None;
        }
    }

    pub(crate) fn check_game_over(&mut self) {
        if self.result.is_some() {
            return;
        }
        let alive: Vec<PlayerId> = self
            .seats
            .iter()
            .copied()
            .filter(|&p| self.alive(p))
            .collect();
        let active_alive: Vec<PlayerId> = alive
            .iter()
            .copied()
            .filter(|&p| self.player(p).kind == PlayerKind::Active)
            .collect();
        let outcome = if alive.is_empty() {
            Some(GameOutcome::Draw {
                reason: "all players lost simultaneously".into(),
            })
        } else if alive.len() == 1 {
            Some(GameOutcome::Win { player: alive[0] })
        } else if active_alive.is_empty() {
            // Only goldfish dummies remain: the deck under test lost.
            Some(GameOutcome::Win { player: alive[0] })
        } else {
            None
        };
        if let Some(o) = outcome {
            self.finish(o, "");
        }
    }

    pub(crate) fn finish(&mut self, outcome: GameOutcome, reason: &str) {
        if self.result.is_some() {
            return;
        }
        let desc = match &outcome {
            GameOutcome::Win { player } => format!("{} wins", self.player(*player).name),
            GameOutcome::Draw { reason } => format!("draw: {reason}"),
        };
        let turn = self.turn.number;
        self.emit(EventKind::GameOver {
            outcome: desc,
            turn,
        });
        self.result = Some(GameResult {
            outcome,
            turn,
            turns_taken: self.players.iter().map(|p| p.turns_taken).collect(),
            reason: reason.into(),
        });
        self.pending = Pending::GameOver;
    }

    pub(crate) fn cap_hit(&mut self, cap: &str, limit: u64) {
        self.emit(EventKind::CapHit {
            cap: cap.into(),
            limit,
        });
        self.finish(
            GameOutcome::Draw {
                reason: format!("safety cap '{cap}' reached ({limit})"),
            },
            "cap",
        );
    }

    pub(crate) fn check_caps(&mut self) {
        if self.zones.battlefield.len() as u32 > self.config.caps.battlefield_objects {
            self.cap_hit(
                "battlefield_objects",
                self.config.caps.battlefield_objects as u64,
            );
            return;
        }
        if self.total_actions > self.config.caps.total_actions {
            self.cap_hit("total_actions", self.config.caps.total_actions as u64);
        } else if self.turn.actions_this_turn > self.config.caps.actions_per_turn {
            self.cap_hit("actions_per_turn", self.config.caps.actions_per_turn as u64);
        }
    }

    // ---------- mulligans ----------

    pub(crate) fn next_mulligan_decision(&mut self) {
        for p in self.seats.clone() {
            let pl = self.player(p);
            if pl.kind == PlayerKind::Active && !pl.kept && !pl.lost {
                self.pending = Pending::Mulligan { player: p };
                return;
            }
        }
        // Everyone kept: begin the first turn.
        self.kx_opening_hands();
        self.flow = Flow::StepStart;
        let first = self.first_active_seat().unwrap_or(0);
        self.begin_turn(first);
    }

    pub(crate) fn do_keep(&mut self, p: PlayerId) {
        let free = if self.config.free_first_mulligan {
            1
        } else {
            0
        };
        let pl = self.player_mut(p);
        pl.kept = true;
        let bottom = pl.mulligans.saturating_sub(free).min(7);
        let mulligans = pl.mulligans;
        let hand: Vec<String> = self.hand(p).iter().map(|&c| self.name(c)).collect();
        self.emit(EventKind::Keep {
            player: p,
            hand,
            mulligans,
        });
        if bottom > 0 && !self.hand(p).is_empty() {
            self.pending = Pending::Bottom {
                player: p,
                remaining: bottom.min(self.hand(p).len() as u32),
            };
        } else {
            self.next_mulligan_decision();
        }
    }

    pub(crate) fn do_mulligan(&mut self, p: PlayerId) {
        let record = self.config.record_events;
        self.config.record_events = false;
        for c in self.hand(p).to_vec() {
            self.move_to(c, Zone::Library(p), true);
        }
        self.config.record_events = record;
        self.shuffle_library(p);
        self.draw(p, 7);
        self.player_mut(p).mulligans += 1;
        let count = self.player(p).mulligans;
        self.emit(EventKind::Mulligan { player: p, count });
        self.pending = Pending::Mulligan { player: p };
    }

    // ---------- turn structure ----------

    pub(crate) fn begin_turn(&mut self, p: PlayerId) {
        self.turn.number += 1;
        if self.turn.number > self.config.max_turns {
            self.turn.number -= 1;
            let limit = self.config.max_turns;
            self.finish(
                GameOutcome::Draw {
                    reason: format!("turn limit {limit} reached"),
                },
                "turn_limit",
            );
            return;
        }
        let prev_active = self.turn.active;
        self.dn_turn_start(prev_active);
        self.turn.active = p;
        self.turn.priority = p;
        self.turn.step = Step::Untap;
        self.turn.passes = 0;
        self.turn.actions_this_turn = 0;
        for pl in self.players.iter_mut() {
            pl.lands_played = 0;
            pl.land_plays_allowed = 1;
            pl.cards_drawn_this_turn = 0;
            pl.life_gained_this_turn = 0;
            pl.spells_cast_this_turn = 0;
            pl.attackers_this_turn = 0;
            pl.life_lost_this_turn = 0;
        }
        self.zone_log.clear();
        self.player_mut(p).turns_taken += 1;
        let pt = self.player(p).turns_taken;
        self.emit(EventKind::TurnStart {
            player: p,
            player_turn: pt,
        });
        self.flow = Flow::StepStart;
    }

    fn next_turn_player(&self) -> Option<PlayerId> {
        let n = self.seats.len();
        let start = self
            .seats
            .iter()
            .position(|&q| q == self.turn.active)
            .unwrap_or(0);
        (1..=n)
            .map(|i| self.seats[(start + i) % n])
            .find(|&q| self.alive(q) && self.player(q).kind == PlayerKind::Active)
    }

    fn skip_first_draw(&self) -> bool {
        let first_turn = self.turn.number == 1;
        first_turn
            && match self.config.skip_first_draw {
                SkipFirstDraw::Always => true,
                SkipFirstDraw::Never => false,
                SkipFirstDraw::Auto => self.seats.len() == 2,
            }
    }

    fn begin_step(&mut self) {
        let step = self.turn.step;
        self.turn.priority = self.turn.active;
        self.turn.passes = 0;
        if self.config.record_events {
            self.emit(EventKind::StepStart { step });
        }
        self.on_step(step);
        let ap = self.turn.active;
        self.flow = Flow::Priority;
        match step {
            Step::Untap => {
                let mut count = 0;
                let mut held: Vec<ObjectId> = vec![];
                for s in self.static_sources() {
                    for st in &self.face_of(s).statics {
                        if let crate::behavior::StaticDef::NoUntap(scope) = st {
                            for id in self.battlefield_of(ap) {
                                if self.in_scope_pub(scope, s, id) {
                                    held.push(id);
                                }
                            }
                        }
                    }
                }
                for id in self.battlefield_of(ap).collect::<Vec<_>>() {
                    if self.obj(id).skip_next_untap {
                        self.obj_mut(id).skip_next_untap = false;
                        continue;
                    }
                    if self.obj(id).tapped
                        && !self.has_kw(id, Keyword::DoesntUntap)
                        && !held.contains(&id)
                    {
                        self.obj_mut(id).tapped = false;
                        count += 1;
                    }
                }
                self.emit(EventKind::Untap { player: ap, count });
                self.flow = Flow::StepEnd;
            }
            Step::Draw => {
                if !self.skip_first_draw() {
                    self.draw(ap, 1);
                }
            }
            Step::DeclareAttackers => {
                self.combat = Some(Combat::default());
                if !self.potential_attackers(ap).is_empty() && !self.attack_targets(ap).is_empty() {
                    self.pending = Pending::DeclareAttackers { player: ap };
                }
            }
            Step::DeclareBlockers => self.next_blocker_decision(),
            Step::FirstStrikeDamage => {
                if !self.any_first_strike() {
                    self.flow = Flow::StepEnd;
                } else {
                    self.start_damage();
                }
            }
            Step::CombatDamage => self.start_damage(),
            Step::Cleanup => {
                let hand = self.hand(ap).len() as u32;
                let max = self.player(ap).max_hand_size;
                let unlimited = self.battlefield_of(ap).any(|id| {
                    self.face_of(id)
                        .statics
                        .iter()
                        .any(|s| matches!(s, crate::behavior::StaticDef::NoMaxHandSize))
                });
                if hand > max && !unlimited {
                    self.pending = Pending::Discard {
                        player: ap,
                        remaining: hand - max,
                    };
                }
                for id in self.zones.battlefield.clone() {
                    let o = self.obj_mut(id);
                    o.damage = 0;
                    o.deathtouch_damaged = false;
                    o.regen_shields = 0;
                }
                self.eot_pumps.clear();
                self.eot_debuffs.clear();
                for (id, d, f) in std::mem::take(&mut self.eot_copies) {
                    if self.try_obj(id).is_some() {
                        let o = self.obj_mut(id);
                        o.def = d;
                        o.face = f;
                        if o.printed_def == Some((d, f)) {
                            o.printed_def = None;
                        }
                        o.copy_mods = None;
                        self.bf_version += 1;
                    }
                }
                if !self.control_until_eot.is_empty() {
                    let turn = self.turn.number;
                    for (id, prev) in std::mem::take(&mut self.control_until_eot) {
                        if self
                            .try_obj(id)
                            .map(|o| o.zone == Zone::Battlefield)
                            .unwrap_or(false)
                        {
                            let o = self.obj_mut(id);
                            o.controller = prev;
                            o.controlled_since = turn;
                        }
                    }
                    self.bf_version += 1;
                }
                if !self.playable_exile.is_empty() {
                    // Permissions end: "this turn" at this cleanup; "until the end of your next
                    // turn" at the cleanup of that player's next turn; others while exiled.
                    let active = self.turn.active;
                    let keep: Vec<bool> = self
                        .playable_exile
                        .iter()
                        .map(|&(c, p, _t, tt, d)| {
                            let exiled = self
                                .try_obj(c)
                                .map(|o| o.zone == Zone::Exile)
                                .unwrap_or(false);
                            let taken = self.player(p).turns_taken;
                            exiled
                                && match d {
                                    0 => false,
                                    1 => taken < tt + 1 || (taken == tt + 1 && active != p),
                                    _ => true,
                                }
                        })
                        .collect();
                    let mut k = keep.into_iter();
                    self.playable_exile.retain(|_| k.next().unwrap_or(false));
                }
                if self.temp_effects.iter().any(|t| t.until_eot) {
                    self.temp_effects.retain(|t| !t.until_eot);
                    self.bf_version += 1;
                }
                if self.animations.iter().any(|a| a.until_eot) {
                    self.animations.retain(|a| !a.until_eot);
                    self.bf_version += 1;
                }
                self.flow = Flow::StepEnd;
            }
            _ => {}
        }
    }

    fn end_step(&mut self) {
        for pl in self.players.iter_mut() {
            pl.pool.clear();
        }
        let step = self.turn.step;
        let next = match step {
            Step::DeclareAttackers
                if self
                    .combat
                    .as_ref()
                    .map(|c| c.attackers.is_empty())
                    .unwrap_or(true) =>
            {
                Some(Step::EndCombat)
            }
            Step::EndCombat => {
                self.combat = None;
                Some(Step::Main2)
            }
            s => s.next(),
        };
        match next {
            Some(s) => {
                self.turn.step = s;
                self.flow = Flow::StepStart;
            }
            None => match self.next_turn_player() {
                Some(p) => self.begin_turn(p),
                None => self.check_game_over(),
            },
        }
    }

    /// Run the game forward until a decision is needed or the game is over.
    pub fn advance(&mut self) {
        let mut guard = 0u32;
        loop {
            guard += 1;
            if guard > 100_000 {
                self.cap_hit("advance_loop", 100_000);
            }
            if self.result.is_some() {
                self.pending = Pending::GameOver;
                return;
            }
            if self.pending != Pending::None {
                return;
            }
            match self.flow {
                Flow::Mulligans => {
                    self.next_mulligan_decision();
                }
                Flow::StepStart => self.begin_step(),
                Flow::Priority => {
                    if self.resolving.is_some() {
                        self.continue_resolution();
                        continue;
                    }
                    if self.run_sbas() {
                        continue;
                    }
                    if self.stack_triggers() {
                        continue;
                    }
                    if self.result.is_some() {
                        continue;
                    }
                    let p = self.turn.priority;
                    if !self.alive(p) || self.player(p).kind != PlayerKind::Active {
                        let order = self.apnap_from(self.turn.active);
                        match order.first() {
                            Some(&q) => self.turn.priority = q,
                            None => {
                                self.check_game_over();
                                continue;
                            }
                        }
                    }
                    self.pending = Pending::Priority {
                        player: self.turn.priority,
                    };
                }
                Flow::StepEnd => {
                    if self.run_sbas() {
                        continue;
                    }
                    if !self.pending_triggers.is_empty() {
                        self.flow = Flow::Priority;
                        continue;
                    }
                    self.end_step();
                }
            }
        }
    }

    /// Run state-based actions repeatedly. Returns true if a decision became pending.
    fn run_sbas(&mut self) -> bool {
        let mut iters = 0;
        loop {
            iters += 1;
            if iters > self.config.caps.sba_iterations {
                self.cap_hit("sba_iterations", self.config.caps.sba_iterations as u64);
                return true;
            }
            let acted = self.state_based_actions();
            if self.pending != Pending::None || self.result.is_some() {
                return true;
            }
            if !acted {
                return false;
            }
        }
    }
}
