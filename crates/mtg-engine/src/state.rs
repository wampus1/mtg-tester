//! Game state: players, objects, zones, turn, pending decision.
use crate::behavior::{CardDef, KeywordSet};
use crate::events::Event;
use crate::mana::ManaPool;
use crate::rng::RngStreams;
use mtg_cards::{Colors, TypeLine};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

pub type PlayerId = u8;

/// Serialize maps with non-string keys as lists of `[key, value]` pairs (JSON-friendly, ordered).
pub mod vecmap {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;
    pub fn serialize<K: Serialize + Ord, V: Serialize, S: Serializer>(
        m: &BTreeMap<K, V>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(m.iter())
    }
    pub fn deserialize<
        'de,
        K: Deserialize<'de> + Ord,
        V: Deserialize<'de>,
        D: Deserializer<'de>,
    >(
        d: D,
    ) -> Result<BTreeMap<K, V>, D::Error> {
        let v: Vec<(K, V)> = Vec::deserialize(d)?;
        Ok(v.into_iter().collect())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ObjectId(pub u32);

impl std::fmt::Display for ObjectId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Index into the game's card definition table.
pub type DefIdx = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Zone {
    Library(PlayerId),
    Hand(PlayerId),
    Battlefield,
    Graveyard(PlayerId),
    Stack,
    Exile,
    Command,
    /// Left the game with an eliminated player.
    Removed,
}

impl Zone {
    pub fn is_hidden(&self) -> bool {
        matches!(self, Zone::Library(_) | Zone::Hand(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Step {
    Untap,
    Upkeep,
    Draw,
    Main1,
    BeginCombat,
    DeclareAttackers,
    DeclareBlockers,
    FirstStrikeDamage,
    CombatDamage,
    EndCombat,
    Main2,
    End,
    Cleanup,
}

impl Step {
    pub fn next(self) -> Option<Step> {
        use Step::*;
        Some(match self {
            Untap => Upkeep,
            Upkeep => Draw,
            Draw => Main1,
            Main1 => BeginCombat,
            BeginCombat => DeclareAttackers,
            DeclareAttackers => DeclareBlockers,
            DeclareBlockers => FirstStrikeDamage,
            FirstStrikeDamage => CombatDamage,
            CombatDamage => EndCombat,
            EndCombat => Main2,
            Main2 => End,
            End => Cleanup,
            Cleanup => return None,
        })
    }
    pub fn is_main(self) -> bool {
        matches!(self, Step::Main1 | Step::Main2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CounterKind {
    PlusOne,
    MinusOne,
    Loyalty,
    Defense,
    Charge,
    Other(u16),
}

impl CounterKind {
    /// Counter kind for a Forge/oracle counter name ("P1P1", "M1M1", "LOYALTY", others by name).
    pub fn named(name: &str) -> CounterKind {
        match name.to_ascii_uppercase().as_str() {
            "P1P1" => CounterKind::PlusOne,
            "M1M1" => CounterKind::MinusOne,
            "LOYALTY" => CounterKind::Loyalty,
            "DEFENSE" => CounterKind::Defense,
            _ => CounterKind::Other((crate::rng::fnv1a64(&name.to_lowercase()) & 0xffff) as u16),
        }
    }
}

/// A game object (card, token, or copy) in some zone. A card that changes zones becomes a new
/// object with a new id (rule 400.7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameObject {
    pub id: ObjectId,
    pub def: DefIdx,
    /// Index of the face currently up / being cast.
    pub face: u8,
    pub owner: PlayerId,
    pub controller: PlayerId,
    pub zone: Zone,
    pub tapped: bool,
    /// Turn number on which the current controller gained control (for summoning sickness).
    pub controlled_since: u32,
    pub damage: i32,
    pub deathtouch_damaged: bool,
    #[serde(with = "vecmap")]
    pub counters: BTreeMap<CounterKind, i32>,
    pub attached_to: Option<ObjectId>,
    pub timestamp: u64,
    pub is_token: bool,
    /// If this object is a commander: (owner, index in owner's commander list).
    pub commander: Option<(PlayerId, u8)>,
    /// For spells on the stack.
    pub x: u32,
    pub targets: Vec<Target>,
    pub cast_from: Option<Zone>,
    #[serde(default)]
    pub mode: u8,
    /// Turn number in which a loyalty ability of this permanent was last activated.
    #[serde(default)]
    pub loyalty_turn: u32,
    /// "As this enters, choose a creature type / color".
    #[serde(default)]
    pub chosen_type: Option<String>,
    #[serde(default)]
    pub chosen_color: Option<mtg_cards::Color>,
    /// Cast with its kicker cost paid (kept when the permanent enters).
    #[serde(default)]
    pub kicked: bool,
    /// Times the kicker was paid (multikicker).
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub kick_times: u8,
    /// Last known (power, mana value) of permanents sacrificed to cast this spell.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sac_lki: Vec<(i32, u32, i32)>,
    /// Total mana spent to cast it, and the colors of that mana (WUBRG bits).
    #[serde(default, skip_serializing_if = "is_zero_u32_s")]
    pub mana_spent: u32,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub colors_spent: u8,
    /// Its own definition while it is a copy of something else (restored when it leaves the
    /// battlefield or the copy effect ends).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printed_def: Option<(DefIdx, u8)>,
    /// Exceptions of the copy effect it is under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_mods: Option<Box<crate::script::CopyMods>>,
    /// Madness: it was discarded into exile and may be cast for its madness cost now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub madness_window: bool,
    /// Base power/toughness set by the effect that created it (X/X tokens).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_pt: Option<(i32, i32)>,
    /// Turn number on which it became saddled (0 = never).
    #[serde(default, skip_serializing_if = "is_zero_u32_s")]
    pub saddled_turn: u32,
    /// It became monstrous.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub monstrous: bool,
    /// Doesn't untap during its controller's next untap step.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_next_untap: bool,
    /// It was cast (it resolved as a spell onto the battlefield).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_cast: bool,
    /// Echo has been dealt with (its first upkeep under this control passed).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub echo_done: bool,
    /// A token copy "except it isn't legendary".
    #[serde(default)]
    pub nonlegendary: bool,
    /// Regeneration shields (until end of turn).
    #[serde(default)]
    pub regen_shields: u32,
    /// Activations of limited abilities this turn: (ability text hash, turn, count).
    #[serde(default)]
    pub ability_uses: Vec<(u64, u32, u32)>,
    /// Alternative cost used to cast this spell (0 = normal cost, k = alt_costs[k-1]).
    #[serde(default)]
    pub alt: u8,
    /// Cast by an effect: 1 = leaves the stack normally, 2 = exiled instead of going to a
    /// graveyard.
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub effect_cast: u8,
    /// Turn number on which it entered its current zone.
    #[serde(default)]
    pub entered_turn: u32,
}

fn is_zero_u32_s(x: &u32) -> bool {
    *x == 0
}

fn is_zero_u8(x: &u8) -> bool {
    *x == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Target {
    Object(ObjectId),
    Player(PlayerId),
    /// No target chosen for an optional ("up to one") target, or a target that became illegal.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AttackTarget {
    Player(PlayerId),
    Planeswalker(ObjectId),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StackItem {
    Spell(ObjectId),
    Ability(AbilityOnStack),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AbilityOnStack {
    pub source: ObjectId,
    pub controller: PlayerId,
    pub kind: AbilityKind,
    pub targets: Vec<Target>,
    #[serde(default)]
    pub event_player: Option<PlayerId>,
    /// The object that caused the trigger (e.g. the spell that was cast).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_object: Option<ObjectId>,
    /// The amount in the trigger event ("that much damage", "that much life").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_amount: Option<i32>,
    /// Last known (power, mana value, toughness) of the permanents sacrificed to pay the cost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sacrificed: Vec<(i32, u32, i32)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AbilityKind {
    Equip,
    /// Triggered ability `index` of face `face` of definition `def`.
    Triggered {
        def: DefIdx,
        face: u8,
        index: u16,
        /// Chosen mode of a modal trigger.
        #[serde(default)]
        mode: u8,
        /// A granted trigger's definition.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        granted: Option<Box<crate::script::TriggerDef>>,
    },
    /// Activated ability `index` (into `FaceDef::activated`, or a granted ability).
    Activated {
        def: DefIdx,
        face: u8,
        index: u16,
        /// A granted ability's definition (it may be gone by the time it resolves).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        granted: Option<Box<crate::script::AbilityDef>>,
    },
    /// A delayed triggered ability that fired (index into `GameState::delayed_fired`).
    Delayed {
        slot: u32,
    },
}

/// A delayed triggered ability waiting for its step ("at the beginning of the next end step").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DelayedTrigger {
    pub controller: PlayerId,
    pub source: ObjectId,
    pub def: DefIdx,
    pub step: Step,
    /// Fires at the first matching step in this turn number or later.
    pub from_turn: u32,
    /// Only on its controller's turn.
    pub controller_turn: bool,
    pub remembered: Vec<ObjectId>,
    pub effects: Vec<crate::script::Effect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerKind {
    /// Controlled by a pilot (or human) through decisions.
    Active,
    /// Goldfish opponent: has a life total, never takes turns or makes decisions.
    Dummy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Player {
    pub id: PlayerId,
    pub name: String,
    pub kind: PlayerKind,
    pub life: i32,
    pub poison: u32,
    /// Player counters other than poison (energy, experience, ...), by Forge name.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub counters: std::collections::BTreeMap<String, u32>,
    pub pool: ManaPool,
    pub lands_played: u32,
    pub land_plays_allowed: u32,
    pub lost: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss_reason: Option<String>,
    /// Damage received from each commander, keyed by (commander owner, commander index).
    #[serde(with = "vecmap")]
    pub commander_damage: BTreeMap<(PlayerId, u8), i32>,
    /// Number of times each of this player's commanders has been cast from the command zone.
    pub commander_casts: Vec<u32>,
    pub commander_defs: Vec<DefIdx>,
    pub commander_identity: Colors,
    pub drew_from_empty: bool,
    pub mulligans: u32,
    pub kept: bool,
    pub max_hand_size: u32,
    pub turns_taken: u32,
    pub cards_drawn_this_turn: u32,
    #[serde(default)]
    pub life_gained_this_turn: u32,
    pub spells_cast_this_turn: u32,
    /// Speed (0 = none, up to 4) and the turn it last increased.
    #[serde(default)]
    pub speed: u8,
    #[serde(default)]
    pub speed_turn: u32,
    /// Creatures this player attacked with this turn (raid).
    #[serde(default)]
    pub attackers_this_turn: u32,
    /// Life this player lost this turn.
    #[serde(default)]
    pub life_lost_this_turn: u32,
    /// Starting card count (for conservation checks).
    pub starting_cards: u32,
    /// Sum of all life changes (for ledger consistency checks).
    pub life_ledger: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Zones {
    pub library: Vec<Vec<ObjectId>>,
    pub hand: Vec<Vec<ObjectId>>,
    pub graveyard: Vec<Vec<ObjectId>>,
    pub battlefield: Vec<ObjectId>,
    pub stack: Vec<StackItem>,
    pub exile: Vec<ObjectId>,
    pub command: Vec<ObjectId>,
    pub removed: Vec<ObjectId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttackerInfo {
    pub id: ObjectId,
    pub target: AttackTarget,
    pub blocked: bool,
    pub blockers: Vec<ObjectId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Combat {
    pub attackers: Vec<AttackerInfo>,
    /// blocker -> attacker it blocks
    #[serde(with = "vecmap")]
    pub blocks: BTreeMap<ObjectId, ObjectId>,
    pub defenders_done: Vec<PlayerId>,
    pub first_strike_dealt: Vec<ObjectId>,
    /// Chosen damage assignments for the current damage step: attacker -> [(target, amount)]
    #[serde(with = "vecmap")]
    pub assignments: BTreeMap<ObjectId, Vec<(DamageTarget, i32)>>,
    pub damage_step_resolved: bool,
    /// "One or more creatures deal combat damage" triggers already fired: (trigger source,
    /// damaged player, damage step).
    #[serde(default)]
    pub once_fired: Vec<(ObjectId, PlayerId, u8)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DamageTarget {
    Object(ObjectId),
    Player(PlayerId),
}

/// A decision the engine is waiting for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Pending {
    None,
    Mulligan {
        player: PlayerId,
    },
    Bottom {
        player: PlayerId,
        remaining: u32,
    },
    Priority {
        player: PlayerId,
    },
    DeclareAttackers {
        player: PlayerId,
    },
    DeclareBlockers {
        player: PlayerId,
    },
    AssignDamage {
        player: PlayerId,
        attacker: ObjectId,
        options: Vec<Vec<(DamageTarget, i32)>>,
    },
    CommanderToCommandZone {
        player: PlayerId,
        object: ObjectId,
    },
    /// Pick objects one at a time (`Action::Pick`), then `FinishDeclaration` once `min` are picked.
    Choose {
        player: PlayerId,
        purpose: String,
        options: Vec<ObjectId>,
        min: u32,
        max: u32,
        picked: Vec<ObjectId>,
    },
    /// Choose targets for a triggered ability being put on the stack.
    ChooseTargets {
        player: PlayerId,
        trigger: PendingTrigger,
        options: Vec<Vec<Target>>,
        /// For modal triggers: the mode of each option.
        #[serde(default)]
        modes: Vec<u8>,
    },
    YesNo {
        player: PlayerId,
        prompt: String,
    },
    /// Cast one of these spells during a resolution (`ChooseOption(i)`); when `optional`,
    /// `ChooseOption(options.len())` declines.
    CastFree {
        player: PlayerId,
        options: Vec<FreeCastOption>,
        optional: bool,
    },
    LegendRule {
        player: PlayerId,
        candidates: Vec<ObjectId>,
    },
    Discard {
        player: PlayerId,
        remaining: u32,
    },
    GameOver,
}

/// A way to cast a card from an effect: face, mode and targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeCastOption {
    pub card: ObjectId,
    pub face: u8,
    pub mode: u8,
    pub targets: Vec<Target>,
}

impl Pending {
    pub fn player(&self) -> Option<PlayerId> {
        use Pending::*;
        match self {
            Mulligan { player }
            | Bottom { player, .. }
            | Priority { player }
            | DeclareAttackers { player }
            | DeclareBlockers { player }
            | AssignDamage { player, .. }
            | CommanderToCommandZone { player, .. }
            | LegendRule { player, .. }
            | Discard { player, .. }
            | Choose { player, .. }
            | ChooseTargets { player, .. }
            | CastFree { player, .. }
            | YesNo { player, .. } => Some(*player),
            None | GameOver => Option::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingTrigger {
    pub source: ObjectId,
    pub def: DefIdx,
    pub face: u8,
    pub controller: PlayerId,
    pub index: u16,
    /// The player who caused the event ("that player").
    #[serde(default)]
    pub event_player: Option<PlayerId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_object: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_amount: Option<i32>,
    /// A trigger granted by another permanent or effect (its definition travels with it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted: Option<Box<crate::script::TriggerDef>>,
}

/// What to do with the objects picked in a `Pending::Choose`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Awaiting {
    Search {
        to: crate::script::SearchDest,
        player: PlayerId,
    },
    Discard {
        player: PlayerId,
    },
    Sacrifice {
        player: PlayerId,
    },
    PutOnTop {
        player: PlayerId,
    },
    Scry {
        player: PlayerId,
        cards: Vec<ObjectId>,
    },
    Surveil {
        player: PlayerId,
        cards: Vec<ObjectId>,
    },
    LandFromHand {
        player: PlayerId,
        tapped: bool,
    },
    Dig {
        player: PlayerId,
        cards: Vec<ObjectId>,
        rest_to_graveyard: bool,
        #[serde(default)]
        to_battlefield: bool,
    },
    ReturnToHand {
        player: PlayerId,
    },
    May {
        effects: Vec<crate::script::Effect>,
    },
    Unless {
        payer: PlayerId,
        cost: mtg_cards::ManaCost,
        effects: Vec<crate::script::Effect>,
        /// The player the effects are bound to (inside "for each player").
        #[serde(default)]
        bound: Option<PlayerId>,
    },
    UnlessX {
        payer: PlayerId,
        /// Mana already resolved (including X).
        mana: mtg_cards::ManaCost,
        cost: crate::script::CostX,
        effects: Vec<crate::script::Effect>,
        pay_then: bool,
        #[serde(default)]
        bound: Option<PlayerId>,
    },
    PayThen {
        payer: PlayerId,
        cost: mtg_cards::ManaCost,
        effects: Vec<crate::script::Effect>,
    },
    /// "Choose one": yes takes the first remaining option, no moves on to the next one.
    ChooseOne {
        player: PlayerId,
        #[serde(default)]
        bound: Option<PlayerId>,
        options: Vec<(String, Vec<crate::script::Effect>)>,
    },
    /// Two piles: yes takes `a`, no takes `b`.
    TwoPiles {
        a: Vec<ObjectId>,
        b: Vec<ObjectId>,
        chosen: Vec<crate::script::Effect>,
        unchosen: Vec<crate::script::Effect>,
        #[serde(default)]
        bound: Option<PlayerId>,
    },
    /// The picked cards are added to the source's chosen cards.
    ChooseCards {
        player: PlayerId,
        remember: bool,
    },
    /// `Effect::DigEx`: the picked cards go to `to`, the rest of `cards` to `rest`.
    DigEx {
        cards: Vec<ObjectId>,
        to: String,
        tapped: bool,
        rest: String,
        random_order: bool,
    },
    /// `Effect::CastFromEffect`: after a cast (or a decline), offer the rest of `cards` while
    /// `remaining` casts are left.
    CastFree {
        cards: Vec<ObjectId>,
        remaining: u32,
        optional: bool,
        exile_after: bool,
        free: bool,
    },
    /// `Effect::SearchEx`: the picked cards from `player`'s library go to `to`.
    SearchEx {
        player: PlayerId,
        to: String,
        tapped: bool,
    },
}

/// An ability or spell in the middle of resolving (resumable across decisions).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resolution {
    pub source: ObjectId,
    pub def: DefIdx,
    pub controller: PlayerId,
    pub targets: Vec<Target>,
    pub x: u32,
    /// Remaining effects, next at the end; each optionally bound to a concrete player.
    pub queue: Vec<(crate::script::Effect, Option<PlayerId>)>,
    pub previous: Vec<ObjectId>,
    /// The spell object to move to the graveyard when done.
    pub spell: Option<ObjectId>,
    #[serde(default)]
    pub event_player: Option<PlayerId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_object: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_amount: Option<i32>,
    /// The last die roll result of this resolution.
    #[serde(default)]
    pub roll: i32,
    /// Last known (controller, power, mana value) of each object target at resolution start.
    #[serde(default)]
    pub target_lki: Vec<(Option<PlayerId>, i32, u32, i32)>,
    pub awaiting: Option<Awaiting>,
    /// A multi-player discard/sacrifice is being applied player by player: each adds the
    /// cards it moved to `previous` instead of replacing them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub previous_accum: bool,
    /// Last known (power, mana value, toughness) of the permanents sacrificed to pay the cost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sacrificed: Vec<(i32, u32, i32)>,
}

/// A temporary or permanent continuous effect created by a spell or ability.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TempEffect {
    pub controller: PlayerId,
    pub source: ObjectId,
    pub statics: Vec<crate::behavior::StaticDef>,
    pub remembered: Vec<ObjectId>,
    pub until_eot: bool,
    /// Ends when its controller's next turn begins (turns taken when created).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_turn_of: Option<u32>,
    /// Identical effects stack: applied `count` times (bonuses multiply).
    #[serde(default = "one_u32")]
    pub count: u32,
}

fn one_u32() -> u32 {
    1
}

/// "Becomes a 3/3 Elemental creature with haste" (until end of turn or permanently).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Animation {
    pub object: ObjectId,
    pub until_eot: bool,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub types: Vec<mtg_cards::CardType>,
    pub subtypes: Vec<String>,
    /// Remove the object's creature subtypes before adding `subtypes`.
    #[serde(default)]
    pub replace_subtypes: bool,
    pub keywords: KeywordSet,
    pub colors: Option<mtg_cards::Colors>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EotPump {
    pub object: ObjectId,
    pub power: i32,
    pub toughness: i32,
    pub keywords: KeywordSet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Flow {
    Mulligans,
    StepStart,
    Priority,
    StepEnd,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnState {
    pub number: u32,
    pub active: PlayerId,
    pub step: Step,
    pub priority: PlayerId,
    pub passes: u32,
    pub actions_this_turn: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkipFirstDraw {
    /// Skip only in two-player games (rule 103.8).
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Caps {
    pub actions_per_turn: u32,
    pub total_actions: u32,
    pub sba_iterations: u32,
    pub stack_depth: u32,
    pub solver_nodes: u64,
    /// Maximum permanents on the battlefield (token explosions); the game ends as a reported draw.
    #[serde(default = "default_bf_cap")]
    pub battlefield_objects: u32,
}

fn default_bf_cap() -> u32 {
    1000
}

impl Default for Caps {
    fn default() -> Self {
        Caps {
            actions_per_turn: 3000,
            total_actions: 200_000,
            sba_iterations: 1000,
            stack_depth: 500,
            solver_nodes: 200_000,
            battlefield_objects: 1000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerSetup {
    pub name: String,
    pub kind: PlayerKind,
    pub commanders: Vec<DefIdx>,
    pub library: Vec<DefIdx>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameConfig {
    pub seed: u64,
    pub starting_life: i32,
    /// Game ends as a draw after this many total turns.
    pub max_turns: u32,
    pub free_first_mulligan: bool,
    pub skip_first_draw: SkipFirstDraw,
    pub record_events: bool,
    pub caps: Caps,
    pub randomize_seats: bool,
    pub max_mulligans: u32,
}

impl Default for GameConfig {
    fn default() -> Self {
        GameConfig {
            seed: 0,
            starting_life: 40,
            max_turns: 60,
            free_first_mulligan: true,
            skip_first_draw: SkipFirstDraw::Auto,
            record_events: true,
            caps: Caps::default(),
            randomize_seats: false,
            max_mulligans: 6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum GameOutcome {
    Win { player: PlayerId },
    Draw { reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameResult {
    pub outcome: GameOutcome,
    pub turn: u32,
    /// Turns taken by each player at game end.
    pub turns_taken: Vec<u32>,
    pub reason: String,
}

/// Effective characteristics of an object after continuous effects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chars {
    pub name: String,
    pub types: TypeLine,
    pub colors: Colors,
    pub power: i32,
    pub toughness: i32,
    pub keywords: KeywordSet,
    pub controller: PlayerId,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct GameState {
    /// Zone changes this turn (last known information), for "entered ... this turn" counts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zone_log: Vec<ZoneLogEntry>,
    pub config: GameConfig,
    #[serde(skip)]
    pub defs: Arc<Vec<CardDef>>,
    /// Oracle ids of `defs`, so a serialized state names the definitions it needs.
    pub def_ids: Vec<String>,
    pub players: Vec<Player>,
    /// Seat order: turn order of player ids.
    pub seats: Vec<PlayerId>,
    #[serde(with = "vecmap")]
    pub objects: BTreeMap<ObjectId, GameObject>,
    pub next_id: u32,
    pub next_timestamp: u64,
    pub zones: Zones,
    pub turn: TurnState,
    pub combat: Option<Combat>,
    pub pending: Pending,
    pub flow: Flow,
    pub rng: RngStreams,
    #[serde(skip)]
    pub events: Vec<Event>,
    pub event_seq: u64,
    pub result: Option<GameResult>,
    pub total_actions: u32,
    /// Every applied action, for replay.
    pub action_log: Vec<(PlayerId, crate::actions::Action)>,
    pub warnings: Vec<String>,
    /// Commanders whose owner declined to move them to the command zone (rule 903.9a); the
    /// choice is not offered again until the object changes zones.
    pub declined_commander_moves: Vec<ObjectId>,
    pub resolving: Option<Resolution>,
    pub pending_triggers: Vec<PendingTrigger>,
    pub eot_pumps: Vec<EotPump>,
    /// "Loses flying until end of turn": keywords removed from objects until cleanup.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub eot_debuffs: Vec<(ObjectId, crate::behavior::KeywordSet)>,
    /// "Becomes a copy ... until end of turn": (object, definition and face to restore).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub eot_copies: Vec<(ObjectId, DefIdx, u8)>,
    #[serde(default)]
    pub animations: Vec<Animation>,
    #[serde(default)]
    pub temp_effects: Vec<TempEffect>,
    /// Exiled cards a player may play: (card, player, turn number created, player's turns taken
    /// when created, duration code as in Effect::ImpulseExile).
    #[serde(default)]
    pub playable_exile: Vec<(ObjectId, PlayerId, u32, u32, u8)>,
    /// Delayed triggered abilities waiting for their step, and fired ones on the stack.
    #[serde(default)]
    pub delayed: Vec<DelayedTrigger>,
    #[serde(default)]
    pub delayed_fired: Vec<DelayedTrigger>,
    /// Objects the next resolution starts with as "previous" (delayed triggers' remembered objects).
    #[serde(default)]
    pub next_previous: Vec<ObjectId>,
    /// Damage prevention shields for this turn: (recipient, remaining, turn number).
    #[serde(default)]
    pub prevention: Vec<(DamageTarget, i32, u32)>,
    /// Once-per-turn triggers that fired: (source, trigger index, turn number).
    #[serde(default)]
    pub trigger_uses: Vec<(ObjectId, u16, u32)>,
    /// Control changes that end at cleanup: (object, previous controller).
    #[serde(default)]
    pub control_until_eot: Vec<(ObjectId, PlayerId)>,
    /// Objects to exile (true) or sacrifice (false) at the beginning of the next end step.
    #[serde(default)]
    pub at_end_step: Vec<(ObjectId, bool)>,
    /// "Exile ... until this leaves the battlefield": (host, exiled card).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_exiles: Vec<(ObjectId, ObjectId)>,
    /// Day (true) or night (false); None until a day/night card appears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<bool>,
    /// Spells cast last turn: by everyone, and the most by a single player (werewolves).
    #[serde(default)]
    pub spells_last_turn_total: u32,
    #[serde(default)]
    pub spells_last_turn_max: u32,
    /// Cards chosen for a source object by `Effect::ChooseCards` (source -> chosen cards).
    #[serde(default, with = "vecmap", skip_serializing_if = "BTreeMap::is_empty")]
    pub chosen_cards: BTreeMap<ObjectId, Vec<ObjectId>>,
    /// Token definitions by token key (appended to `defs` at game start).
    pub token_defs: BTreeMap<String, DefIdx>,
    /// Incremented whenever battlefield membership or attachment order changes.
    #[serde(default)]
    pub bf_version: u64,
    /// Cache: (bf_version, permanents with static abilities sorted by timestamp).
    #[serde(skip)]
    pub static_cache: std::cell::RefCell<Option<(u64, Vec<ObjectId>)>>,
    /// Objects remembered by the temporary effect currently being applied (layer scratch).
    #[serde(skip)]
    pub temp_remembered: std::cell::Cell<usize>,
    /// The object causing the triggers currently being scanned (scratch).
    #[serde(skip)]
    pub event_object_ctx: Option<ObjectId>,
    /// The amount of the event whose triggers are being scanned (scratch).
    #[serde(skip)]
    pub event_amount_ctx: Option<i32>,
    /// X of the effect being executed (for "mana value X or less" selectors).
    #[serde(skip)]
    pub x_ctx: std::cell::Cell<u32>,
    /// Paying for a convoke spell: untapped creatures are mana sources (scratch).
    #[serde(skip)]
    pub convoke_ctx: std::cell::Cell<bool>,
    /// Base power/toughness for tokens being created by the current effect.
    #[serde(skip)]
    pub token_pt_ctx: Option<(i32, i32)>,
    /// Permanents with combat-restriction statics, per battlefield version.
    #[serde(skip)]
    pub restrict_cache: std::cell::RefCell<Option<(u64, Vec<ObjectId>)>>,
    /// State of keyword / replacement mechanics (see `kwext`).
    #[serde(default)]
    pub kx: crate::kwext::GameExt,
}

impl std::fmt::Debug for GameState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "GameState(turn {}, step {:?}, pending {:?})",
            self.turn.number, self.turn.step, self.pending
        )
    }
}

impl GameState {
    pub fn obj(&self, id: ObjectId) -> &GameObject {
        self.objects
            .get(&id)
            .unwrap_or_else(|| panic!("no object {id}"))
    }
    pub fn obj_mut(&mut self, id: ObjectId) -> &mut GameObject {
        self.objects
            .get_mut(&id)
            .unwrap_or_else(|| panic!("no object {id}"))
    }
    pub fn try_obj(&self, id: ObjectId) -> Option<&GameObject> {
        self.objects.get(&id)
    }
    pub fn def_of(&self, id: ObjectId) -> &CardDef {
        &self.defs[self.obj(id).def as usize]
    }
    pub fn face_of(&self, id: ObjectId) -> &crate::behavior::FaceDef {
        if self.is_face_down(id) {
            return &crate::kwext::FACE_DOWN;
        }
        let o = self.obj(id);
        let d = &self.defs[o.def as usize];
        &d.faces[(o.face as usize).min(d.faces.len() - 1)]
    }
    pub fn name(&self, id: ObjectId) -> String {
        self.try_obj(id)
            .map(|o| self.defs[o.def as usize].name.clone())
            .unwrap_or_else(|| format!("{id}"))
    }
    pub fn player(&self, p: PlayerId) -> &Player {
        &self.players[p as usize]
    }
    pub fn player_mut(&mut self, p: PlayerId) -> &mut Player {
        &mut self.players[p as usize]
    }
    pub fn alive(&self, p: PlayerId) -> bool {
        !self.players[p as usize].lost
    }
    /// Players that make decisions and are still in the game, in seat order starting at `from`.
    pub fn apnap_from(&self, from: PlayerId) -> Vec<PlayerId> {
        let n = self.seats.len();
        let start = self.seats.iter().position(|&p| p == from).unwrap_or(0);
        (0..n)
            .map(|i| self.seats[(start + i) % n])
            .filter(|&p| self.alive(p) && self.players[p as usize].kind == PlayerKind::Active)
            .collect()
    }
    pub fn opponents(&self, p: PlayerId) -> Vec<PlayerId> {
        self.seats
            .iter()
            .copied()
            .filter(|&q| q != p && self.alive(q))
            .collect()
    }
    pub fn battlefield_of(&self, p: PlayerId) -> impl Iterator<Item = ObjectId> + '_ {
        self.zones
            .battlefield
            .iter()
            .copied()
            .filter(move |&id| self.obj(id).controller == p)
    }
    pub fn hand(&self, p: PlayerId) -> &[ObjectId] {
        &self.zones.hand[p as usize]
    }
    pub fn library(&self, p: PlayerId) -> &[ObjectId] {
        &self.zones.library[p as usize]
    }
    pub fn stack_objects(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.zones.stack.iter().filter_map(|s| match s {
            StackItem::Spell(id) => Some(*id),
            _ => None,
        })
    }
    pub fn is_over(&self) -> bool {
        self.result.is_some()
    }
}

/// One zone change this turn, as the object last existed before it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneLogEntry {
    pub def: DefIdx,
    pub face: u8,
    pub from: Zone,
    pub to: Zone,
    pub controller: PlayerId,
    pub owner: PlayerId,
    pub is_token: bool,
}
