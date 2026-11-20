//! Structured game events. Serialized in the shared event shape
//! `{game_id, seq, turn, phase, actor, type, object_ids, zone_from, zone_to, payload}`.
use crate::state::{ObjectId, PlayerId, Step, Zone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventKind {
    GameStart {
        seed: u64,
        seats: Vec<PlayerId>,
    },
    Shuffle {
        player: PlayerId,
    },
    Draw {
        player: PlayerId,
        card: ObjectId,
        name: String,
    },
    DrawFromEmpty {
        player: PlayerId,
    },
    Mulligan {
        player: PlayerId,
        count: u32,
    },
    Keep {
        player: PlayerId,
        hand: Vec<String>,
        mulligans: u32,
    },
    PutOnBottom {
        player: PlayerId,
        card: ObjectId,
        name: String,
    },
    TurnStart {
        player: PlayerId,
        player_turn: u32,
    },
    StepStart {
        step: Step,
    },
    LandPlayed {
        player: PlayerId,
        card: ObjectId,
        name: String,
    },
    SpellCast {
        player: PlayerId,
        card: ObjectId,
        name: String,
        cost: String,
        mana_value: u32,
        from: Zone,
        x: u32,
    },
    ManaPaid {
        player: PlayerId,
        sources: Vec<ObjectId>,
        produced: Vec<String>,
        life: u32,
        budget_hit: bool,
    },
    AbilityActivated {
        player: PlayerId,
        source: ObjectId,
        name: String,
        ability: String,
    },
    Resolve {
        card: ObjectId,
        name: String,
    },
    Fizzle {
        card: ObjectId,
        name: String,
    },
    ZoneChange {
        old: ObjectId,
        new: ObjectId,
        name: String,
        from: Zone,
        to: Zone,
    },
    Untap {
        player: PlayerId,
        count: u32,
    },
    Attack {
        attacker: ObjectId,
        name: String,
        target: String,
    },
    Block {
        blocker: ObjectId,
        attacker: ObjectId,
        name: String,
    },
    BlockRemoved {
        blocker: ObjectId,
        reason: String,
    },
    Damage {
        source: ObjectId,
        source_name: String,
        target: String,
        amount: i32,
        combat: bool,
    },
    LifeChange {
        player: PlayerId,
        delta: i32,
        life: i32,
        reason: String,
    },
    CommanderDamage {
        player: PlayerId,
        commander: String,
        total: i32,
    },
    Poison {
        player: PlayerId,
        total: u32,
    },
    Attach {
        attachment: ObjectId,
        to: ObjectId,
    },
    Unattach {
        attachment: ObjectId,
    },
    Sba {
        action: String,
        object: Option<ObjectId>,
    },
    Discard {
        player: PlayerId,
        card: ObjectId,
        name: String,
    },
    PlayerLost {
        player: PlayerId,
        reason: String,
    },
    GameOver {
        outcome: String,
        turn: u32,
    },
    Decision {
        player: PlayerId,
        action: String,
    },
    CapHit {
        cap: String,
        limit: u64,
    },
    Warning {
        message: String,
    },
    TriggerQueued {
        source: ObjectId,
        name: String,
        text: String,
    },
    PilotReason {
        player: PlayerId,
        reason: String,
    },
    /// An action by a scripted opponent model (not a card).
    External {
        actor: PlayerId,
        action: String,
        target: String,
    },
    TokenCreated {
        token: ObjectId,
        name: String,
        player: PlayerId,
    },
    EffectApplied {
        source_name: String,
        effect: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub turn: u32,
    pub step: Step,
    #[serde(flatten)]
    pub kind: EventKind,
}

impl Event {
    /// Object ids mentioned by this event.
    pub fn object_ids(&self) -> Vec<ObjectId> {
        use EventKind::*;
        match &self.kind {
            Draw { card, .. }
            | PutOnBottom { card, .. }
            | LandPlayed { card, .. }
            | SpellCast { card, .. }
            | Resolve { card, .. }
            | Fizzle { card, .. }
            | Discard { card, .. } => vec![*card],
            ZoneChange { old, new, .. } => vec![*old, *new],
            Attack { attacker, .. } => vec![*attacker],
            Block {
                blocker, attacker, ..
            } => vec![*blocker, *attacker],
            Damage { source, .. } => vec![*source],
            Attach { attachment, to } => vec![*attachment, *to],
            ManaPaid { sources, .. } => sources.clone(),
            _ => vec![],
        }
    }
}
