//! Card Script DSL v1 (data). Scripts are produced by the rule-based parser or loaded from
//! override files (JSON). Every type here is serde-(de)serializable with unknown fields rejected,
//! so a script file is schema-checked on load.
use crate::behavior::Keyword;
use crate::mana::ManaType;
use crate::state::CounterKind;
use mtg_cards::{CardType, ManaCost};
use serde::{Deserialize, Serialize};

pub const DSL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    You,
    Opponents,
    Any,
}

/// Object filter used for targets, "each", counts and searches.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Selector {
    /// Object must have at least one of these types (empty = any).
    pub any_type: Vec<CardType>,
    /// Object must have all of these types.
    pub all_types: Vec<CardType>,
    pub subtypes: Vec<String>,
    pub not_types: Vec<CardType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller: Option<Who>,
    pub other: bool,
    pub basic: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_mv: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tapped: Option<bool>,
    /// Must (or must not) be a commander.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commander: Option<bool>,
    /// Must have at least one of these colors (bitmask of Colors; 0 = any).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub colors_any: u8,
    /// Must have none of these colors.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub colors_none: u8,
    /// Colorless (true) / colored (false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colorless: Option<bool>,
    /// Multicolored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multicolor: Option<bool>,
    /// Must have (true) / lack (false) these keywords.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<(crate::behavior::Keyword, bool)>,
    /// Numeric comparisons on power, toughness or mana value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compare: Vec<(StatKind, Cmp, i32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attacking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legendary: Option<bool>,
    /// Only the source itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub self_only: bool,
    /// Has the creature type chosen for the source ("of the chosen type").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen_type: bool,
    /// Has the color chosen for the source.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen_color: bool,
    /// One of the objects a temporary effect remembers ("target creature ... this turn").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remembered: bool,
    /// Counter comparisons: (counter name, comparison, number).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub counters: Vec<(String, Cmp, i32)>,
    /// Not basic ("nonbasic land").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nonbasic: bool,
    /// Snow.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub snow: bool,
    /// The permanent the source is attached to ("enchanted creature", "equipped creature").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attached_by_source: bool,
    /// Saddled this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saddled: Option<bool>,
    /// Monstrous (true) / not monstrous (false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monstrous: Option<bool>,
    /// Historic: an artifact, a legendary, or a Saga.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub historic: bool,
    /// Is (true) / is not (false) one of the cards chosen for the source ("ChosenCard").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_card: Option<bool>,
    /// Alternatives with different properties: matches if any of them matches (the other
    /// fields are then unused).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub or: Vec<Selector>,
    /// Has this name ("a card named ...").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Must have none of these subtypes ("non-Human").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_subtypes: Vec<String>,
    /// Was (not) kicked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kicked: Option<bool>,
    /// Was (not) cast; with `cast_from`, cast from that zone ("hand", "graveyard", "exile").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_cast: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cast_from: Option<String>,
    /// Entered the battlefield this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entered_this_turn: Option<bool>,
    /// Has any counters on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_counters: Option<bool>,
    /// Equipped / enchanted (by any Equipment / Aura).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equipped: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enchanted: Option<bool>,
    /// Modified: has counters, is equipped, or is enchanted by an Aura its controller controls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<bool>,
    /// Was dealt damage this turn (has damage marked).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damaged: Option<bool>,
    /// Attacked / blocked in the current combat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attacked_this_combat: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_this_combat: Option<bool>,
    /// Comparisons of power, toughness or mana value against a computed amount.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compare_amount: Vec<(StatKind, Cmp, Amount)>,
}

/// In a selector comparison, "X" of the resolving spell or ability ("mana value X or less").
pub const X_SENTINEL: i32 = i32::MIN + 1;

fn is_zero(x: &u8) -> bool {
    *x == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatKind {
    Power,
    Toughness,
    ManaValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cmp {
    LT,
    LE,
    EQ,
    NE,
    GE,
    GT,
}

impl Cmp {
    pub fn parse(s: &str) -> Option<Cmp> {
        Some(match s {
            "LT" => Cmp::LT,
            "LE" => Cmp::LE,
            "EQ" => Cmp::EQ,
            "NE" => Cmp::NE,
            "GE" => Cmp::GE,
            "GT" => Cmp::GT,
            _ => return None,
        })
    }
    pub fn test(self, a: i32, b: i32) -> bool {
        match self {
            Cmp::LT => a < b,
            Cmp::LE => a <= b,
            Cmp::EQ => a == b,
            Cmp::NE => a != b,
            Cmp::GE => a >= b,
            Cmp::GT => a > b,
        }
    }
}

impl Selector {
    /// Uses game-state/history fields (evaluated on the object as it is now, so not usable
    /// where last known information is needed).
    pub fn uses_state(&self) -> bool {
        self.kicked.is_some()
            || self.was_cast.is_some()
            || self.entered_this_turn.is_some()
            || self.has_counters.is_some()
            || self.equipped.is_some()
            || self.enchanted.is_some()
            || self.modified.is_some()
            || self.damaged.is_some()
            || self.attacked_this_combat.is_some()
            || self.blocked_this_combat.is_some()
            || !self.compare_amount.is_empty()
            || self
                .or
                .iter()
                .any(|o| o.uses_state() || !o.not_subtypes.is_empty())
    }

    /// Needs effective characteristics (keywords, power, colors) to evaluate.
    pub fn needs_chars(&self) -> bool {
        !self.keywords.is_empty()
            || !self.compare.is_empty()
            || self.colors_any != 0
            || self.colors_none != 0
            || self.colorless.is_some()
            || self.multicolor.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    /// Creature, player, planeswalker or battle.
    AnyTarget,
    Player,
    Opponent,
    Permanent,
    Spell,
    /// A card in a graveyard.
    GraveyardCard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetSpec {
    pub kind: TargetKind,
    #[serde(default)]
    pub filter: Selector,
    /// "up to one target": may choose no target.
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Amount {
    N(i32),
    X,
    /// Number of objects matching the selector (on the battlefield).
    Count(Selector),
    /// Power of target i as it last existed (last known information).
    TargetPower(u8),
    /// Mana value of target i (last known information).
    TargetManaValue(u8),
    /// Toughness (last known) of the object that is target `n`.
    TargetToughness(u8),
    /// Number of counters of this kind on the source.
    CountersOnSelf(String),
    /// Number of cards matching the selector in graveyards ("graveyard") or hands ("hand");
    /// the selector's controller refers to the owner.
    CountZone {
        zone: String,
        filter: Selector,
    },
    /// The source's power.
    SourcePower,
    /// The source's current toughness (0 if it is not on the battlefield).
    SourceToughness,
    /// The controller's life total.
    YourLife,
    /// Devotion: mana symbols of these colors (bitmask) among permanents you control.
    Devotion(u8),
    /// One amount if the source was kicked, another if not.
    IfKicked(i32, i32),
    /// Life the controller gained this turn.
    LifeGainedThisTurn,
    /// Number of opponents still in the game.
    Opponents,
    /// Counters of this kind the controller has (energy).
    YourCounters(String),
    /// Creatures the controller attacked with this turn (raid).
    AttackersThisTurn,
    /// Times the source was kicked (multikicker).
    TimesKicked,
    /// Nonland cards among the previous effect's objects (connive: nonland cards discarded).
    PreviousNonland,
    /// The previous effect's objects that match a selector ("if it's a Spirit").
    PreviousMatching(Selector),
    /// Mana spent to cast the source.
    ManaSpent,
    /// Colors of mana spent to cast the source (converge).
    ColorsSpent,
    /// Mana spent to cast the triggering spell.
    EventObjectManaSpent,
    /// Cards in the hand of the player who caused the trigger.
    EventPlayerHandSize,
    /// Opponents' statistics: the highest poison counters ("poison"), the most cards in a
    /// graveyard ("graveyard"), the lowest life total ("life").
    OpponentsStat(String),
    /// Total last-known power of the permanents sacrificed to pay the cost.
    SacrificedPower,
    /// Total mana value of the permanents sacrificed to pay the cost.
    SacrificedManaValue,
    /// Total last-known toughness of the permanents sacrificed to pay the cost.
    SacrificedToughness,
    /// Cards in the hand of the player who is target `n`.
    TargetHandSize(u8),
    /// The result of the last die roll in this resolution.
    RollResult,
    /// About the objects the previous effect moved/remembered: how many, total mana value,
    /// total power.
    PreviousCount,
    /// Power / mana value of the object that caused the trigger.
    EventObjectPower,
    EventObjectToughness,
    EventObjectManaValue,
    PreviousManaValue,
    PreviousPower,
    /// The amount in the trigger event ("that much damage", "that much life").
    EventAmount,
    /// `yes` if `amount` compares true against `n`, else `no`.
    Compare {
        amount: Box<Amount>,
        cmp: Cmp,
        n: i32,
        yes: i32,
        no: i32,
    },
    /// Basic land types among lands the controller controls.
    Domain,
    /// Card types among cards in the controller's graveyard (delirium).
    GraveyardCardTypes,
    /// Cards the controller drew this turn.
    DrawnThisTurn,
    /// Life the controller's opponents lost this turn, in total.
    OpponentsLifeLostThisTurn,
    /// Party size of the controller (Cleric, Rogue, Warrior, Wizard; up to one each).
    Party,
    /// Objects that moved to zone `to` ("battlefield", "graveyard", "exile", "hand",
    /// "stack" = cast) this turn, from `from` if given, matching the selector as they last
    /// existed (types, controller, token only).
    EnteredThisTurn {
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        filter: Selector,
    },
    /// Sum of two amounts.
    Sum(Box<Amount>, Box<Amount>),
    /// Product of two amounts.
    Product(Box<Amount>, Box<Amount>),
    /// Forge arithmetic on an amount: plus, minus, nminus (n - amount), times, halfup,
    /// halfdown, negative, limitmax, limitmin.
    Math {
        amount: Box<Amount>,
        op: String,
        n: i32,
    },
}

impl Amount {
    /// Apply a `Math` operator.
    pub fn apply_op(op: &str, v: i32, n: i32) -> i32 {
        match op {
            "plus" => v + n,
            "minus" => v - n,
            "nminus" => n - v,
            "times" => v * n,
            "halfup" => (v + 1).div_euclid(2),
            "halfdown" => v.div_euclid(2),
            "negative" => -v,
            "limitmax" => v.min(n),
            "limitmin" => v.max(n),
            _ => v,
        }
    }

    pub fn fixed(n: i32) -> Amount {
        Amount::N(n)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerRef {
    You,
    EachOpponent,
    EachPlayer,
    /// The player chosen as target number i (or the controller of target object i).
    Target(u8),
    /// The player who caused the trigger ("that player").
    EventPlayer,
    /// The current player of a "for each player" loop.
    Iterated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjRef {
    Target(u8),
    /// The source object itself.
    This,
    /// Every permanent matching the selector.
    Each(Selector),
    /// The permanent this Aura/Equipment is attached to.
    Attached,
    /// Objects created or moved by the previous effect in this ability (e.g. "it", "them").
    Previous,
    /// The object that caused the trigger (e.g. the spell that was cast).
    EventObject,
    /// The source card in whatever zone it is (not on the stack): "return CARDNAME from
    /// your graveyard".
    SelfCard,
    /// The cards chosen for the source by `Effect::ChooseCards` ("the chosen creature").
    Chosen,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DamageTo {
    Target(u8),
    Players(PlayerRef),
    /// Defined objects ("that creature").
    Objects(ObjRef),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchDest {
    Hand,
    Battlefield { tapped: bool },
    LibraryTop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toughness: Option<i32>,
    pub type_line: String,
    #[serde(default)]
    pub colors: String,
    #[serde(default)]
    pub keywords: Vec<Keyword>,
    /// Rules text compiled with the same parser (e.g. Treasure's mana ability).
    #[serde(default)]
    pub text: String,
}

impl TokenSpec {
    pub fn key(&self) -> String {
        format!(
            "{}|{:?}/{:?}|{}|{}|{:?}|{}",
            self.name,
            self.power,
            self.toughness,
            self.type_line,
            self.colors,
            self.keywords,
            self.text
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// At the beginning of the next end step, exile (or sacrifice) these objects.
    AtEndStep {
        what: ObjRef,
        exile: bool,
    },
    /// Damage dealt by other objects (the first of `from`): "it deals damage equal to its power".
    DamageFrom {
        from: ObjRef,
        to: DamageTo,
        n: Amount,
    },
    /// Prevent the next N damage that would be dealt to target `target` this turn.
    PreventNext {
        target: u8,
        n: u32,
    },
    /// For each of these players (in turn order), do the effects with that player as
    /// `PlayerRef::Iterated`.
    ForEachPlayer {
        who: PlayerRef,
        effects: Vec<Effect>,
    },
    /// Move up to N cards matching the filter from your `zone` ("hand" | "graveyard") to `to`;
    /// the cards are chosen by a fixed rule (highest mana value first).
    MoveChosen {
        zone: String,
        filter: Selector,
        n: u32,
        to: SearchDest,
    },
    /// Move all cards matching the filter from the graveyards of `who` to `to`
    /// ("battlefield" | "hand" | "library" | "exile").
    MoveAllFromGraveyard {
        who: PlayerRef,
        filter: Selector,
        to: String,
    },
    /// Sacrifice the objects (the source itself, or defined permanents you control).
    SacrificeObj {
        what: ObjRef,
    },
    /// Each object in `a` fights each in `b` (they deal damage equal to their power to each other).
    Fight {
        a: ObjRef,
        b: ObjRef,
    },
    /// Attach the Aura/Equipment `what` to the permanent `to`.
    Attach {
        what: ObjRef,
        to: ObjRef,
    },
    /// Put permanents on top (or at the bottom) of their owners' libraries.
    PutOnLibrary {
        what: ObjRef,
        top: bool,
    },
    /// Reveal cards from the top of your library until one matches; it goes to `found_to`
    /// ("hand", "battlefield", "graveyard"); the rest go to `rest_to` ("bottom", "graveyard", "exile").
    DigUntil {
        filter: Selector,
        found_to: String,
        rest_to: String,
    },
    /// Create a delayed triggered ability: at the beginning of `step` ("end", "end_combat",
    /// "upkeep") of this turn or the next, do `effects` (with `remember` as "previous").
    Delayed {
        step: String,
        next_turn: bool,
        #[serde(default)]
        controller_turn: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remember: Option<ObjRef>,
        effects: Vec<Effect>,
    },
    /// Gain control of objects (until end of turn, or permanently); optionally untap them and
    /// give them haste until end of turn.
    GainControl {
        what: ObjRef,
        until_eot: bool,
        #[serde(default)]
        untap: bool,
        #[serde(default)]
        haste: bool,
    },
    /// Exile the top N cards of your library; you may play them: duration 0 = this turn,
    /// 1 = until the end of your next turn, 2 = while they stay exiled, 3 = no play permission.
    ImpulseExile {
        n: Amount,
        duration: u8,
    },
    /// Create N token copies of each object (copiable values: its card definition and face).
    CopyToken {
        what: ObjRef,
        n: Amount,
        #[serde(default)]
        tapped: bool,
        /// Keywords the copies gain until end of turn (e.g. haste).
        #[serde(default)]
        haste: bool,
        /// The copies aren't legendary.
        #[serde(default)]
        nonlegendary: bool,
        /// At the beginning of the next end step: "exile" / "sacrifice" the copies.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at_eot: Option<String>,
    },
    /// Proliferate (choices by rule: your counters, opponents' -1/-1 and poison counters).
    Proliferate,
    /// Effects of keyword / replacement mechanics (see `kwext`).
    Kw(crate::kwext::KwEffect),
    /// The effects happen only if the condition holds on resolution.
    If {
        condition: Condition,
        effects: Vec<Effect>,
        /// Done instead when the condition does not hold ("otherwise, ...").
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        otherwise: Vec<Effect>,
    },
    /// A temporary (until end of turn) or permanent (emblem) continuous effect: static abilities
    /// that apply while it lasts. `remember` binds "IsRemembered" selectors to these objects.
    TempStatic {
        statics: Vec<crate::behavior::StaticDef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remember: Option<ObjRef>,
        until_eot: bool,
        /// Lasts until its controller's next turn.
        #[serde(default)]
        until_next_turn: bool,
    },
    /// The next time each object would be destroyed this turn, regenerate it instead.
    Regenerate {
        what: ObjRef,
    },
    /// `what` becomes a copy of `of` (its copiable values: the card it is, or what it copies),
    /// until end of turn or permanently.
    BecomeCopy {
        what: ObjRef,
        of: ObjRef,
        until_eot: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mods: Option<CopyMods>,
    },
    /// The objects become something else: types, base P/T, keywords, colors.
    Animate {
        what: ObjRef,
        #[serde(default)]
        power: Option<i32>,
        #[serde(default)]
        toughness: Option<i32>,
        #[serde(default)]
        types: Vec<mtg_cards::CardType>,
        #[serde(default)]
        subtypes: Vec<String>,
        #[serde(default)]
        replace_subtypes: bool,
        #[serde(default)]
        keywords: Vec<crate::behavior::Keyword>,
        #[serde(default)]
        colors: Option<mtg_cards::Colors>,
        /// Until end of turn (false: permanently).
        until_eot: bool,
    },
    /// Until end of turn, objects get +P/+T where P and T are computed amounts (negated if set).
    PumpBy {
        what: ObjRef,
        power: Amount,
        toughness: Amount,
        #[serde(default)]
        negate: (bool, bool),
        #[serde(default)]
        keywords: Vec<crate::behavior::Keyword>,
    },
    /// Put objects (from exile, graveyard or hand) onto the battlefield under their owner's control.
    ReturnToBattlefield {
        what: ObjRef,
        #[serde(default)]
        tapped: bool,
    },
    Draw {
        who: PlayerRef,
        n: Amount,
    },
    Discard {
        who: PlayerRef,
        n: Amount,
    },
    GainLife {
        who: PlayerRef,
        n: Amount,
    },
    LoseLife {
        who: PlayerRef,
        n: Amount,
    },
    DamageTarget {
        target: u8,
        n: Amount,
    },
    DamagePlayers {
        who: PlayerRef,
        n: Amount,
    },
    DamageEach {
        filter: Selector,
        n: Amount,
    },
    Destroy {
        what: ObjRef,
    },
    Exile {
        what: ObjRef,
    },
    Bounce {
        what: ObjRef,
    },
    Tap {
        what: ObjRef,
    },
    Untap {
        what: ObjRef,
    },
    /// "Look at / reveal the top N cards of your library": they become the remembered objects
    /// (only those matching `filter`, if given). Nothing moves.
    PeekTop {
        n: Amount,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<Selector>,
    },
    /// "Target creature loses flying until end of turn."
    LoseKeywords {
        what: ObjRef,
        keywords: Vec<Keyword>,
    },
    /// Roll an N-sided die: the result is `Amount::RollResult`; the effects of the matching
    /// result ranges (inclusive) happen.
    RollDice {
        sides: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        results: Vec<(i32, i32, Vec<Effect>)>,
    },
    /// The objects become saddled until end of turn.
    Saddle {
        what: ObjRef,
    },
    /// "It becomes day" / "it becomes night".
    SetDay(bool),
    /// Monstrosity N: if this isn't monstrous, put N +1/+1 counters on it; it becomes monstrous.
    Monstrosity {
        n: Amount,
    },
    /// "It doesn't untap during its controller's next untap step."
    /// "Gains protection from the color of your choice until end of turn" (choice by a fixed
    /// rule: the most common color among opponents' permanents), or from a given color.
    GainProtection {
        what: ObjRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<mtg_cards::Color>,
        /// Use the source's chosen color.
        #[serde(default)]
        chosen: bool,
    },
    /// Move N matching cards from `who`'s `from` zone ("hand" | "graveyard" | "library") to
    /// `to` ("exile" | "hand" | "graveyard" | "battlefield" | "library"), picked by a fixed rule
    /// (highest mana value first when you choose, lowest when they choose). `linked`: exiled
    /// until the source leaves the battlefield.
    TakeFromZone {
        who: PlayerRef,
        from: String,
        filter: Selector,
        n: Amount,
        to: String,
        #[serde(default)]
        they_choose: bool,
        #[serde(default)]
        linked: bool,
    },
    /// Discard chosen by a rule: "you" (the controller picks: highest mana value first),
    /// "random", or "all" matching cards.
    DiscardSelected {
        who: PlayerRef,
        filter: Selector,
        n: Amount,
        rule: String,
    },
    /// "N damage divided as you choose among targets `first`..`first+count`": by a fixed rule,
    /// creatures get lethal damage in order and the last target gets the rest.
    DamageDivided {
        first: u8,
        count: u8,
        n: Amount,
    },
    /// "Choose a color" / "choose a creature type" for the source (fixed rule: the most common
    /// among the controller's cards).
    ChooseForSource {
        /// "color" | "type"
        what: String,
    },
    /// Flip a coin: `win` effects if the controller wins the flip, else `lose`.
    FlipCoin {
        #[serde(default)]
        win: Vec<Effect>,
        #[serde(default)]
        lose: Vec<Effect>,
    },
    /// Echo: the first time this resolves for the permanent, sacrifice it unless its
    /// controller pays the cost.
    Echo {
        cost: ManaCost,
    },
    SkipNextUntap {
        what: ObjRef,
    },
    /// "Reveal a creature card from your hand" / "reveal any number of red cards" / "reveals a
    /// card at random": the revealed cards from `who`'s hand are remembered. `rule`: "one"
    /// (highest mana value), "all" (every matching card), "random".
    RevealFromHand {
        who: PlayerRef,
        filter: Selector,
        n: Amount,
        rule: String,
    },
    /// "Target player reveals their hand": the revealed cards are remembered.
    RevealHand {
        who: PlayerRef,
    },
    /// "Amass Zombies N": create a 0/0 Army token if you control no Army, then put N +1/+1
    /// counters on an Army you control.
    Amass {
        token: TokenSpec,
        n: Amount,
    },
    /// "Exile ... until this leaves the battlefield": returns when the source leaves.
    ExileLinked {
        what: ObjRef,
    },
    /// "You get {E}{E}": counters on players (energy, experience, ...).
    PlayerCounters {
        who: PlayerRef,
        counter: String,
        n: Amount,
    },
    /// Pay a resolution-time cost: "unless `payer` pays" (`pay_then` false: the effects happen if
    /// they don't) or "you may pay; if you do" (`pay_then`: the effects happen if paid).
    UnlessX {
        payer: PlayerRef,
        cost: CostX,
        effects: Vec<Effect>,
        #[serde(default)]
        pay_then: bool,
    },
    /// "You may pay {cost}. If you do, ...": the controller decides.
    PayThen {
        cost: ManaCost,
        effects: Vec<Effect>,
    },
    /// "Untap up to N lands": untaps that many tapped matching permanents you control.
    UntapUpTo {
        filter: Selector,
        n: Amount,
    },
    Sacrifice {
        who: PlayerRef,
        filter: Selector,
        n: Amount,
    },
    /// Copy a spell on the stack; the copies keep the original's targets and choices.
    CopySpell {
        what: ObjRef,
        n: Amount,
    },
    CounterSpell {
        target: u8,
        /// "Counter target spell unless its controller pays {N}": the controller pays whenever able.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unless: Option<ManaCost>,
        /// The countered spell is exiled instead of going to the graveyard.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        exile: bool,
    },
    CreateToken {
        token: TokenSpec,
        n: Amount,
        #[serde(default)]
        tapped: bool,
        /// Computed base power/toughness ("an X/X token, where X is ...").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pt: Option<(Amount, Amount)>,
    },
    Search {
        filter: Selector,
        n: u32,
        to: SearchDest,
        /// Who searches their library (default: you). "Its controller may search ..." uses a target's controller.
        #[serde(default = "you", skip_serializing_if = "is_you")]
        who: PlayerRef,
    },
    PutLandFromHand {
        tapped: bool,
    },
    Scry {
        n: u32,
    },
    Surveil {
        n: u32,
    },
    Mill {
        who: PlayerRef,
        n: Amount,
    },
    AddCounters {
        what: ObjRef,
        kind: CounterKind,
        n: Amount,
    },
    Pump {
        what: ObjRef,
        power: i32,
        toughness: i32,
        #[serde(default)]
        keywords: Vec<Keyword>,
    },
    AddMana {
        produce: Vec<ManaType>,
        #[serde(default)]
        any_color: u32,
    },
    /// Add `n` times the `per` units ("add {R} for each Goblin"), or `n` units of one of `set`
    /// (`choose`: picked by a fixed rule), or `n` of the source's chosen color (`chosen`).
    AddManaN {
        #[serde(default)]
        per: Vec<ManaType>,
        n: Amount,
        #[serde(default)]
        set: Option<crate::mana::ManaTypeSet>,
        #[serde(default)]
        chosen: bool,
    },
    ExtraLandPlays {
        n: u32,
    },
    ReturnFromGraveyard {
        target: u8,
        to: SearchDest,
    },
    /// Draw then put N cards from hand on top of library (Brainstorm-style).
    PutFromHandOnTop {
        n: u32,
    },
    /// "You may" wrapper.
    May {
        effects: Vec<Effect>,
    },
    /// Look at the top N cards, put up to `take` matching cards into your hand, the rest on the
    /// bottom (or into the graveyard).
    Dig {
        n: u32,
        take: u32,
        filter: Selector,
        rest_to_graveyard: bool,
        /// The taken cards go onto the battlefield instead of into the hand.
        #[serde(default)]
        to_battlefield: bool,
        /// As many as possible must be taken ("put all of them into your hand").
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mandatory: bool,
    },
    /// Return N permanents you control matching the selector to their owner's hand (you choose).
    ReturnChosen {
        filter: Selector,
        n: u32,
    },
    /// Do `effects` unless `payer` pays `cost` (the payer decides).
    Unless {
        payer: PlayerRef,
        cost: ManaCost,
        effects: Vec<Effect>,
    },
    /// Exile all cards from the graveyards of these players.
    ExileGraveyard {
        who: PlayerRef,
    },
    /// Put N counters of a named kind on objects (charge, quest, ...).
    AddNamedCounters {
        what: ObjRef,
        counter: String,
        n: Amount,
    },
    /// Each player in `who` (APNAP order) chooses one of the options and its effects happen
    /// (at random instead if `random`). Options that start with a cost the payer can't pay are
    /// unavailable; when none is available, `fallback` happens.
    ChooseOne {
        who: PlayerRef,
        /// (description, effects) per option.
        options: Vec<(String, Vec<Effect>)>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fallback: Vec<Effect>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        random: bool,
        /// The chosen effects run with the chooser as `PlayerRef::Iterated` ("you" in the text).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        bind: bool,
    },
    /// "Separate these cards into two piles": the piles are made by a fixed rule (the card with
    /// the highest mana value alone, the rest in the other pile); `chooser` picks a pile. The
    /// `chosen` / `unchosen` effects then run with that pile as the previous objects.
    TwoPiles {
        what: ObjRef,
        chooser: PlayerRef,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        chosen: Vec<Effect>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unchosen: Vec<Effect>,
    },
    /// Put the objects into their owners' graveyards (not destruction).
    ToGraveyard {
        what: ObjRef,
    },
    /// Internal: the previous objects become these (used by `TwoPiles`).
    SetPrevious {
        ids: Vec<crate::state::ObjectId>,
    },
    /// Each permanent matching the filter is sacrificed by its controller.
    SacrificeAll {
        filter: Selector,
    },
    /// Each player in `who` (in APNAP order) chooses up to `n` (at least `min`) cards in `zone`
    /// ("battlefield" | "hand" | "graveyard" | "exile") matching `filter` (relative to the
    /// controller); they become the source's chosen cards (`ObjRef::Chosen`, `chosen_card`).
    ChooseCards {
        who: PlayerRef,
        zone: String,
        filter: Selector,
        n: Amount,
        min: Amount,
        /// Only cards the chooser controls (owns, outside the battlefield).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        own: bool,
        /// Only cards this player controls (owns, outside the battlefield).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        of: Option<PlayerRef>,
        /// One card of each of these types (each a separate choice of one).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        each_type: Vec<CardType>,
        /// Chosen at random instead.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        random: bool,
        /// Hint for the chooser: what follows is bad for the chosen cards.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        harmful: bool,
        /// The chosen cards also become the "previous" objects (Forge RememberChosen).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        remember: bool,
    },
    /// Look at the top `n` cards of `who`'s library. The controller picks up to `take` cards
    /// matching `filter` (any number when `take` is None; exactly as many as possible unless
    /// `optional`), or every matching card when `all`; the picked cards go to `to` and the
    /// rest to `rest`. Zones: "hand" (owner's), "battlefield" (under the controller),
    /// "exile", "graveyard", "library:<pos>" (0 = top, -1 = bottom). The picked cards are
    /// remembered ("previous").
    DigEx {
        who: PlayerRef,
        n: Amount,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        take: Option<Amount>,
        #[serde(default)]
        all: bool,
        #[serde(default)]
        filter: Selector,
        #[serde(default)]
        optional: bool,
        to: String,
        #[serde(default)]
        tapped: bool,
        rest: String,
        /// The rest go in a random order (otherwise their order is kept).
        #[serde(default)]
        random_order: bool,
    },
    /// Search `who`'s library for up to `n` cards matching `filter` (any number when None)
    /// and put them into `to` (zones as for `DigEx`, plus "library:0" = on top after the
    /// shuffle); then shuffle. The found cards are remembered.
    SearchEx {
        who: PlayerRef,
        filter: Selector,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        n: Option<Amount>,
        to: String,
        #[serde(default)]
        tapped: bool,
        /// As many as possible must be found ("search for a card" with Forge's Mandatory).
        #[serde(default)]
        mandatory: bool,
        /// Other zones of the searcher also searched ("your library and/or graveyard"):
        /// "graveyard", "hand".
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<String>,
    },
    /// Cast spells from among cards during the resolution ("you may cast it without paying its
    /// mana cost"): the defined cards `what`, or else the cards matching `filter` in `zone`
    /// ("hand" | "graveyard" | "exile") of any player. Up to `n` casts (all when None); lands
    /// are not played. `free`: without paying the mana cost (otherwise the cost is paid).
    /// `exile_after`: the spell is exiled instead of going to a graveyard.
    CastFromEffect {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        what: Option<ObjRef>,
        #[serde(default)]
        zone: String,
        #[serde(default)]
        filter: Selector,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        n: Option<Amount>,
        #[serde(default)]
        optional: bool,
        #[serde(default)]
        free: bool,
        #[serde(default)]
        exile_after: bool,
    },
    /// Move objects (permanents, spells, or cards in any zone) to `to`: "hand" (owner's),
    /// "battlefield" (under their owner), "exile", "graveyard", "library:<pos>" (0 = top,
    /// -1 = bottom, k = k cards from the top) or "library_shuffle" (then shuffle). The moved
    /// objects are remembered.
    MoveTo {
        what: ObjRef,
        to: String,
        #[serde(default)]
        tapped: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerEvent {
    /// This permanent enters the battlefield.
    EntersSelf,
    /// Another permanent matching the selector enters under its controller's control.
    Enters(Selector),
    DiesSelf,
    /// A creature matching the selector dies.
    Dies(Selector),
    /// You (the controller) cast a spell matching the selector.
    YouCast(Selector),
    AttacksSelf,
    CombatDamageToPlayerSelf,
    UpkeepYours,
    EndStepYours,
    /// Draw step / "whenever you draw a card" not yet.
    LandfallYours,
    /// At the beginning of each player's upkeep.
    UpkeepEach,
    /// At the beginning of combat on your turn.
    BeginCombatYours,
    /// A creature you control matching the selector deals combat damage to a player.
    CombatDamageToPlayer(Selector),
    /// An opponent casts a spell matching the selector ("that player" = the caster).
    OpponentCasts(Selector),
    /// An opponent draws a card ("that player" = the drawer).
    OpponentDraws,
    /// The creature this Equipment/Aura is attached to dies / attacks / deals combat damage to a player.
    AttachedDies,
    AttachedAttacks,
    AttachedCombatDamageToPlayer,
    /// Saga chapter N (a lore counter brought this saga to N).
    Chapter(u8),
    /// At the beginning of your precombat main phase.
    PrecombatMainYours,
    /// At the beginning of each end step.
    EndStepEach,
    /// Whenever you gain life.
    YouGainLife,
    /// Whenever you draw a card (Some(n): only your n-th card each turn).
    YouDraw(Option<u32>),
    /// Whenever this creature becomes blocked.
    BlockedSelf,
    /// Whenever this creature blocks.
    BlocksSelf,
    /// At the beginning of `step` of any player's turn (who None), yours or each opponent's.
    StepOf {
        step: crate::state::Step,
        who: Option<Who>,
    },
    /// Whenever you attack (once per combat, if at least one creature attacks).
    YouAttack,
    /// Whenever any player casts a spell matching the selector ("that player" = the caster).
    AnyCast(Selector),
    /// Whenever a creature matching the selector attacks (controller-relative).
    Attacks(Selector),
    /// Whenever this deals damage (combat or not) to a player.
    DamageToPlayerSelfAny,
    /// Whenever this deals combat damage to a player (if `to_player`) or to a permanent matching
    /// `to_objects`.
    CombatDamageSelfTo {
        to_player: bool,
        to_objects: Option<Selector>,
    },
    /// Whenever one or more creatures you control matching the selector deal combat damage to
    /// a player (once per player per damage step).
    CombatDamageOnce(Selector),
    /// Whenever a matching attacker becomes blocked by a matching creature (once per blocker).
    /// The triggering object is the other creature of the pair.
    BlockPair {
        attacker: Selector,
        blocker: Selector,
    },
    /// Whenever this becomes the target of a spell or ability (controlled by `by`, relative
    /// to this permanent's controller; spells only if `spells_only`).
    BecomesTargetSelf {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<Who>,
        #[serde(default)]
        spells_only: bool,
    },
    /// Whenever this becomes tapped.
    BecomesTappedSelf,
    /// When this becomes monstrous.
    MonstrousSelf,
    /// Whenever a player (`who`, relative to this controller) attacks with one or more matching
    /// creatures.
    AttackWith {
        filter: Selector,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        who: Option<Who>,
    },
    /// Whenever a matching creature attacks alone (the attacker is the triggering object).
    AttacksAlone(Selector),
    /// When this leaves the battlefield (to the named zone: "exile", "hand", "library",
    /// "graveyard"; None = anywhere).
    LeavesSelf(Option<String>),
    /// Whenever a matching permanent leaves the battlefield (to the named zone, or anywhere).
    Leaves {
        filter: Selector,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    /// When you cycle this card (it triggers from the graveyard).
    CycledSelf,
    /// Whenever you cast a spell that targets this (heroic).
    YouCastTargetingSelf(Selector),
    /// Whenever a matching source deals damage to a matching recipient. Selectors are from the
    /// trigger source's controller's view; `self_only` in a selector means the trigger source.
    Damage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<Selector>,
        /// The source is the permanent the trigger source is attached to.
        #[serde(default)]
        source_attached: bool,
        /// Players it may be dealt to: None = no players; Some(None) = any player.
        #[serde(default)]
        to_players: Option<Option<Who>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_objects: Option<Selector>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combat: Option<bool>,
    },
    /// Trigger events of keyword mechanics (see `kwext`).
    Kw(crate::kwext::KwTrigger),
}

/// A condition checked on the battlefield from the controller's point of view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    /// The casting player (the trigger's "that player", else the controller) has cast this many
    /// spells this turn ("your second spell each turn"). Checked when the trigger event happens.
    CasterSpellCount {
        min: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u32>,
    },
    /// The number of the given objects (remembered, targeted, this) matching the filter is
    /// within [min, max]. Only meaningful during a resolution.
    DefinedMatches {
        what: ObjRef,
        filter: Selector,
        min: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u32>,
    },
    /// The source was cast with its kicker paid.
    Kicked,
    /// The source was cast (it entered from the stack).
    WasCast,
    /// Spells cast last turn: `total` = by all players in [min, max]; otherwise the most by a
    /// single player is at least `min` (werewolves).
    SpellsLastTurn {
        min: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u32>,
        total: bool,
    },
    /// It is day (`true`) / night.
    IsDay(bool),
    /// The controller's speed is 4.
    MaxSpeed,
    /// X of the resolving spell or ability is at least N (for "X target creatures").
    XAtLeast(u32),
    /// A computed amount is within [min, max].
    AmountIn {
        amount: Amount,
        min: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u32>,
    },
    /// The number of permanents matching the selector is within [min, max].
    Present {
        filter: Selector,
        min: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u32>,
    },
    /// It is the controller's turn.
    YourTurn,
    /// It is not the controller's turn.
    NotYourTurn,
    /// All of these conditions hold.
    All(Vec<Condition>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerDef {
    pub event: TriggerEvent,
    /// Intervening "if" clause: checked when the trigger event happens and on resolution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Condition>,
    #[serde(default)]
    pub targets: Vec<TargetSpec>,
    pub effects: Vec<Effect>,
    pub text: String,
    /// "This ability triggers only once each turn."
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once_per_turn: bool,
    /// Modal trigger ("choose one —"): the mode is chosen when the trigger is put on the stack;
    /// each mode has its own targets and effects (`targets`/`effects` are then empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<(Vec<TargetSpec>, Vec<Effect>)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CostDef {
    pub mana: Option<ManaCost>,
    pub tap: bool,
    pub sacrifice_self: bool,
    pub pay_life: u32,
    /// Pay N energy counters ({E}).
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub pay_energy: u32,
    /// "Activate only during ...": allowed step ranges (inclusive), any player's turn.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<(crate::state::Step, crate::state::Step)>,
    pub discard_self: bool,
    /// Tap N untapped permanents you control matching the selector (not {T}).
    pub tap_others: Option<(u32, Selector)>,
    /// Sacrifice N other permanents you control matching the selector.
    pub sacrifice_other: Option<(u32, Selector)>,
    /// Planeswalker loyalty cost: +N or -N loyalty counters (once per turn, sorcery speed).
    pub loyalty: Option<i32>,
    /// Discard N cards (any) as a cost.
    pub discard_cards: u32,
    /// Remove N +1/+1 counters from this permanent as a cost.
    pub remove_plus_counters: u32,
    /// Exile this card (from the zone the ability works in) as a cost.
    #[serde(default)]
    pub exile_self: bool,
    /// Exile N other cards matching the selector from your graveyard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exile_from_graveyard: Option<(u32, Selector)>,
    /// Remove N counters of a named kind from this permanent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_counters: Option<(String, u32)>,
    /// {Q}: untap this permanent as a cost.
    #[serde(default)]
    pub untap_self: bool,
    /// "Activate only if ..." condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activate_if: Option<Condition>,
    /// The discarded cards must match this filter ("discard a creature card").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_filter: Option<Selector>,
    /// Crew N: tap any number of other untapped creatures you control with total power N or more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crew: Option<u32>,
    /// Station: tap another untapped creature you control (its power is the event amount).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub station: bool,
    /// "Activate only once each turn" (N times per turn).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_turn_limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AbilityZone {
    Battlefield,
    Hand,
    Graveyard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbilityDef {
    pub cost: CostDef,
    pub sorcery_speed: bool,
    pub zone: AbilityZone,
    #[serde(default)]
    pub targets: Vec<TargetSpec>,
    pub effects: Vec<Effect>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpellDef {
    #[serde(default)]
    pub targets: Vec<TargetSpec>,
    pub effects: Vec<Effect>,
    /// Modal spells: each mode is a list of effects with its own targets; `choose` modes are picked.
    #[serde(default)]
    pub modes: Vec<(Vec<TargetSpec>, Vec<Effect>)>,
    #[serde(default)]
    pub choose: u32,
}

/// A cost paid during resolution ("unless they discard a card", "you may pay X life").
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CostX {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mana: Option<ManaCost>,
    /// Generic mana computed at resolution (X).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generic: Option<Amount>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub life: u32,
    /// Discard N cards matching (chosen by a fixed rule: lowest mana value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard: Option<(u32, Selector)>,
    /// Sacrifice N permanents matching (fixed rule: lowest mana value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sacrifice: Option<(u32, Selector)>,
}

/// Exceptions to a copy effect (CR 707.9): "except it's an artifact in addition to its other
/// types", "except it isn't legendary", "with base power and toughness 4/4", "has flying".
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CopyMods {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<mtg_cards::CardType>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtypes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<crate::behavior::Keyword>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pt: Option<(i32, i32)>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nonlegendary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// An alternative way to cast a spell (overload, "you may pay {0} rather than ... if you control a commander").
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AltCost {
    pub cost: ManaCost,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Condition>,
    /// Replacement spell text (overload: "target" becomes "each").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spell: Option<SpellDef>,
    pub label: String,
    /// Multikicker: how many times the kicker is paid with this cost.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub times: u32,
    /// Life paid as part of the cost (Force of Will, Snuff Out).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub life: u32,
    /// Exile another card from your hand matching this (Force of Will: a blue card).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exile_from_hand: Option<Selector>,
    /// Sacrifice a permanent matching this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sacrifice: Option<Selector>,
    /// How many to sacrifice (Fireblast: two Mountains); 0 means 1.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub sacrifice_n: u32,
    /// Return N permanents you control matching this to their owner's hand (Daze).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_to_hand: Option<(u32, Selector)>,
    /// Discard N other cards from your hand matching this (fixed rule: lowest mana value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard: Option<(u32, Selector)>,
    /// Exile N cards from your graveyard matching this (fixed rule: lowest mana value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exile_from_graveyard: Option<(u32, Selector)>,
}

fn is_zero_u32(x: &u32) -> bool {
    *x == 0
}

/// Turn a targeted spell into its overloaded version: each target spec becomes "each" matching.
pub fn overload(sp: &SpellDef) -> Option<SpellDef> {
    fn conv(e: &Effect, specs: &[TargetSpec]) -> Option<Effect> {
        let each = |i: &u8| -> Option<ObjRef> {
            let t = specs.get(*i as usize)?;
            if t.kind != TargetKind::Permanent {
                return None;
            }
            Some(ObjRef::Each(t.filter.clone()))
        };
        Some(match e {
            Effect::Destroy {
                what: ObjRef::Target(i),
            } => Effect::Destroy { what: each(i)? },
            Effect::Exile {
                what: ObjRef::Target(i),
            } => Effect::Exile { what: each(i)? },
            Effect::Bounce {
                what: ObjRef::Target(i),
            } => Effect::Bounce { what: each(i)? },
            Effect::Tap {
                what: ObjRef::Target(i),
            } => Effect::Tap { what: each(i)? },
            Effect::Untap {
                what: ObjRef::Target(i),
            } => Effect::Untap { what: each(i)? },
            Effect::Pump {
                what: ObjRef::Target(i),
                power,
                toughness,
                keywords,
            } => Effect::Pump {
                what: each(i)?,
                power: *power,
                toughness: *toughness,
                keywords: keywords.clone(),
            },
            Effect::AddCounters {
                what: ObjRef::Target(i),
                kind,
                n,
            } => Effect::AddCounters {
                what: each(i)?,
                kind: *kind,
                n: n.clone(),
            },
            Effect::DamageTarget { target, n } => {
                let t = specs.get(*target as usize)?;
                if t.kind != TargetKind::Permanent {
                    return None;
                }
                Effect::DamageEach {
                    filter: t.filter.clone(),
                    n: n.clone(),
                }
            }
            other => {
                // Effects that do not reference targets are kept.
                let mut probe = vec![other.clone()];
                offset_targets(&mut probe, 100);
                if probe[0] != *other {
                    return None;
                }
                other.clone()
            }
        })
    }
    if sp.targets.is_empty() || !sp.modes.is_empty() {
        return None;
    }
    let effects: Option<Vec<Effect>> = sp.effects.iter().map(|e| conv(e, &sp.targets)).collect();
    Some(SpellDef {
        targets: vec![],
        effects: effects?,
        modes: vec![],
        choose: 0,
    })
}

/// Static cost reduction: spells you cast matching `filter` cost `generic` less.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CostReduction {
    pub filter: Selector,
    pub generic: u32,
    /// Affinity-style: reduction counts objects; applies to this card only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per: Option<Selector>,
    #[serde(default)]
    pub self_only: bool,
    /// Self reductions: a general amount (overrides `generic`/`per`) and a condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<Amount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Condition>,
}

/// Human-readable text for an effect (used for explanations and round-trip checks).
fn you() -> PlayerRef {
    PlayerRef::You
}
fn is_you(p: &PlayerRef) -> bool {
    *p == PlayerRef::You
}

pub fn describe(e: &Effect) -> String {
    use Effect::*;
    let amt = |a: &Amount| match a {
        Amount::N(n) => n.to_string(),
        Amount::X => "X".into(),
        Amount::Count(_) => "a count".into(),
        Amount::TargetPower(i) => format!("target {i}'s power"),
        Amount::TargetManaValue(i) => format!("target {i}'s mana value"),
        Amount::CountersOnSelf(k) => format!("the number of {k} counters on it"),
        Amount::CountZone { zone, .. } => format!("the number of matching cards in {zone}s"),
        Amount::SourcePower => "its power".into(),
        Amount::SourceToughness => "its toughness".into(),
        Amount::YourLife => "your life total".into(),
        Amount::Devotion(_) => "your devotion".into(),
        Amount::IfKicked(a, b) => format!("{a} if kicked, else {b}"),
        Amount::LifeGainedThisTurn => "the life you gained this turn".into(),
        Amount::Opponents => "the number of opponents".into(),
        Amount::YourCounters(k) => format!("your {} counters", k.to_lowercase()),
        Amount::PreviousCount => "the number of those cards".into(),
        Amount::EventObjectPower => "its power".into(),
        Amount::EventObjectManaValue => "its mana value".into(),
        Amount::AttackersThisTurn => "the creatures you attacked with this turn".into(),
        Amount::TimesKicked => "the number of times it was kicked".into(),
        Amount::PreviousNonland => "the nonland cards among them".into(),
        Amount::PreviousMatching(_) => "those of them matching".into(),
        Amount::ManaSpent => "the mana spent to cast it".into(),
        Amount::ColorsSpent => "the colors of mana spent to cast it".into(),
        Amount::EventObjectManaSpent => "the mana spent to cast that spell".into(),
        Amount::EventPlayerHandSize => "the cards in that player's hand".into(),
        Amount::OpponentsStat(k) => format!("opponents' {k}"),
        Amount::SacrificedPower => "the sacrificed creature's power".into(),
        Amount::SacrificedManaValue => "the sacrificed permanent's mana value".into(),
        Amount::SacrificedToughness => "the sacrificed creature's toughness".into(),
        Amount::TargetToughness(i) => format!("target {i}'s toughness"),
        Amount::EventObjectToughness => "its toughness".into(),
        Amount::TargetHandSize(_) => "the cards in that player's hand".into(),
        Amount::RollResult => "the result".into(),
        Amount::PreviousManaValue => "its mana value".into(),
        Amount::PreviousPower => "its power".into(),
        Amount::EventAmount => "that much".into(),
        Amount::Compare { yes, no, .. } => format!("{yes} or {no}"),
        Amount::Math { op, n, .. } => format!("an amount ({op} {n})"),
        Amount::Domain => "the number of basic land types among your lands".into(),
        Amount::GraveyardCardTypes => "the card types in your graveyard".into(),
        Amount::DrawnThisTurn => "the cards you drew this turn".into(),
        Amount::OpponentsLifeLostThisTurn => "the life your opponents lost this turn".into(),
        Amount::Party => "your party size".into(),
        Amount::EnteredThisTurn { to, .. } => format!("the matching cards put into {to} this turn"),
        Amount::Sum(..) | Amount::Product(..) => "a computed amount".into(),
    };
    match e {
        Draw { who, n } => format!("{who:?} draws {}", amt(n)),
        Discard { who, n } => format!("{who:?} discards {}", amt(n)),
        GainLife { who, n } => format!("{who:?} gains {} life", amt(n)),
        LoseLife { who, n } => format!("{who:?} loses {} life", amt(n)),
        DamageTarget { target, n } => format!("{} damage to target {target}", amt(n)),
        DamagePlayers { who, n } => format!("{} damage to {who:?}", amt(n)),
        DamageEach { n, .. } => format!("{} damage to each matching permanent", amt(n)),
        Destroy { what } => format!("destroy {what:?}"),
        Exile { what } => format!("exile {what:?}"),
        Bounce { what } => format!("return {what:?} to hand"),
        Tap { what } => format!("tap {what:?}"),
        Untap { what } => format!("untap {what:?}"),
        Echo { cost } => format!("echo {cost}"),
        Monstrosity { n } => format!("monstrosity {}", amt(n)),
        RollDice { sides, .. } => format!("roll a d{sides}"),
        Saddle { what } => format!("{what:?} becomes saddled"),
        SetDay(d) => {
            if *d {
                "it becomes day".into()
            } else {
                "it becomes night".into()
            }
        }
        FlipCoin { .. } => "flip a coin".into(),
        ChooseForSource { what } => format!("choose a {what}"),
        DamageDivided { n, .. } => format!("{} damage divided among targets", amt(n)),
        TakeFromZone {
            who, from, to, n, ..
        } => {
            format!("move {} card(s) from {who:?}'s {from} to {to}", amt(n))
        }
        DiscardSelected { who, n, rule, .. } => {
            format!("{who:?} discards {} ({rule})", amt(n))
        }
        GainProtection { what, .. } => format!("{what:?} gains protection from a color"),
        LoseKeywords { what, keywords } => format!("{what:?} loses {keywords:?}"),
        SkipNextUntap { what } => format!("{what:?} doesn't untap next untap step"),
        RevealFromHand { who, rule, .. } => format!("{who:?} reveals card(s) from hand ({rule})"),
        RevealHand { who } => format!("{who:?} reveals their hand"),
        Amass { token, n } => format!("amass {} {}", token.name, amt(n)),
        ExileLinked { what } => format!("exile {what:?} until this leaves the battlefield"),
        PeekTop { n, .. } => format!("look at the top {} card(s) of your library", amt(n)),
        PlayerCounters { who, counter, n } => {
            format!(
                "{who:?} gets {} {} counter(s)",
                amt(n),
                counter.to_lowercase()
            )
        }
        UnlessX {
            cost,
            effects,
            pay_then,
            ..
        } => format!(
            "{} {cost:?}: {}",
            if *pay_then { "may pay" } else { "unless paid" },
            effects.iter().map(describe).collect::<Vec<_>>().join(", ")
        ),
        PayThen { cost, effects } => format!(
            "you may pay {cost}; if you do: {}",
            effects.iter().map(describe).collect::<Vec<_>>().join(", ")
        ),
        UntapUpTo { n, .. } => format!("untap up to {} of your permanents", amt(n)),
        Sacrifice { who, n, .. } => format!("{who:?} sacrifices {}", amt(n)),
        CounterSpell { target, .. } => format!("counter target spell {target}"),
        CopySpell { what, n } => format!("copy spell {what:?} {} time(s)", amt(n)),
        CreateToken { token, n, .. } => format!("create {} {} token(s)", amt(n), token.name),
        Search { n, to, .. } => format!("search for {n} card(s) to {to:?}"),
        PutLandFromHand { .. } => "put a land from hand onto the battlefield".into(),
        Scry { n } => format!("scry {n}"),
        Surveil { n } => format!("surveil {n}"),
        Mill { who, n } => format!("{who:?} mills {}", amt(n)),
        AddCounters { what, kind, n } => format!("put {} {kind:?} counter(s) on {what:?}", amt(n)),
        Pump {
            what,
            power,
            toughness,
            ..
        } => format!("{what:?} gets {power:+}/{toughness:+} until end of turn"),
        AddMana { produce, any_color } => format!("add {:?} + {any_color} of any color", produce),
        AddManaN { per, n, .. } => format!("add {per:?} x {}", amt(n)),
        ExtraLandPlays { n } => format!("play {n} additional land(s) this turn"),
        ReturnFromGraveyard { to, .. } => format!("return target card from graveyard to {to:?}"),
        PutFromHandOnTop { n } => format!("put {n} card(s) from hand on top"),
        May { effects } => format!(
            "may: {}",
            effects.iter().map(describe).collect::<Vec<_>>().join(", ")
        ),
        Dig { n, take, .. } => format!("look at the top {n}, take up to {take}"),
        ReturnChosen { n, .. } => format!("return {n} permanent(s) you control to hand"),
        AddNamedCounters { what, counter, n } => {
            format!("put {} {counter} counter(s) on {what:?}", amt(n))
        }
        ExileGraveyard { who } => format!("exile the graveyard of {who:?}"),
        DigEx {
            who,
            n,
            take,
            all,
            to,
            rest,
            ..
        } => format!(
            "look at the top {} of {who:?}'s library; put {} into {to}, the rest into {rest}",
            amt(n),
            if *all {
                "all matching".to_string()
            } else {
                take.as_ref()
                    .map(|t| format!("up to {}", amt(t)))
                    .unwrap_or_else(|| "any number".into())
            }
        ),
        SearchEx { who, n, to, .. } => format!(
            "{who:?} searches for {} card(s) to {to}",
            n.as_ref()
                .map(amt)
                .unwrap_or_else(|| "any number of".into())
        ),
        MoveTo { what, to, .. } => format!("move {what:?} to {to}"),
        CastFromEffect {
            what, zone, free, ..
        } => format!(
            "cast spells from {}{}",
            match what {
                Some(w) => format!("{w:?}"),
                None => format!("matching cards in {zone}"),
            },
            if *free {
                " without paying their mana cost"
            } else {
                ""
            }
        ),
        ReturnToBattlefield { what, .. } => format!("put {what:?} onto the battlefield"),
        Regenerate { what } => format!("regenerate {what:?}"),
        Proliferate => "proliferate".into(),
        Kw(k) => k.describe(),
        AtEndStep { what, exile } => format!(
            "{} {what:?} at the beginning of the next end step",
            if *exile { "exile" } else { "sacrifice" }
        ),
        DamageFrom { from, n, .. } => format!("{from:?} deals {} damage", amt(n)),
        PreventNext { target, n } => format!("prevent the next {n} damage to target {target}"),
        ForEachPlayer { who, effects } => format!(
            "for each of {who:?}: {}",
            effects.iter().map(describe).collect::<Vec<_>>().join(", ")
        ),
        MoveChosen { zone, n, to, .. } => {
            format!("put {n} chosen card(s) from your {zone} to {to:?}")
        }
        MoveAllFromGraveyard { who, to, .. } => {
            format!("move all matching cards from the graveyards of {who:?} to {to}")
        }
        SacrificeObj { what } => format!("sacrifice {what:?}"),
        Fight { a, b } => format!("{a:?} fights {b:?}"),
        Attach { what, to } => format!("attach {what:?} to {to:?}"),
        PutOnLibrary { what, top } => format!(
            "put {what:?} on the {} of its owner's library",
            if *top { "top" } else { "bottom" }
        ),
        DigUntil { found_to, .. } => format!("reveal cards until a match; put it into {found_to}"),
        Delayed { step, effects, .. } => format!(
            "at the beginning of the next {step}: {}",
            effects.iter().map(describe).collect::<Vec<_>>().join(", ")
        ),
        GainControl {
            what, until_eot, ..
        } => format!(
            "gain control of {what:?}{}",
            if *until_eot { " until end of turn" } else { "" }
        ),
        ImpulseExile { n, duration } => format!(
            "exile the top {} card(s){}",
            amt(n),
            match duration {
                0 => "; you may play them this turn",
                1 => "; you may play them until the end of your next turn",
                2 => "; you may play them while they stay exiled",
                _ => "",
            }
        ),
        CopyToken { what, n, .. } => format!("create {} token copies of {what:?}", amt(n)),
        If { effects, .. } => format!(
            "if the condition holds: {}",
            effects.iter().map(describe).collect::<Vec<_>>().join(", ")
        ),
        TempStatic { until_eot, .. } => {
            if *until_eot {
                "a continuous effect until end of turn".into()
            } else {
                "an emblem".into()
            }
        }
        BecomeCopy {
            what,
            of,
            until_eot,
            ..
        } => format!(
            "{what:?} becomes a copy of {of:?}{}",
            if *until_eot { " until end of turn" } else { "" }
        ),
        Animate {
            what,
            power,
            toughness,
            types,
            ..
        } => format!(
            "{what:?} becomes {} {:?}{}",
            match (power, toughness) {
                (Some(p), Some(t)) => format!("{p}/{t}"),
                _ => String::new(),
            },
            types,
            ""
        ),
        PumpBy {
            what,
            power,
            toughness,
            negate,
            ..
        } => format!(
            "{what:?} gets {}{}/{}{} until end of turn",
            if negate.0 { "-" } else { "+" },
            amt(power),
            if negate.1 { "-" } else { "+" },
            amt(toughness)
        ),
        Unless {
            payer,
            cost,
            effects,
        } => format!(
            "unless {payer:?} pays {cost}: {}",
            effects.iter().map(describe).collect::<Vec<_>>().join(", ")
        ),
        SacrificeAll { .. } => "each matching permanent is sacrificed".into(),
        TwoPiles { what, chooser, .. } => {
            format!("{what:?} are separated into two piles; {chooser:?} chooses one")
        }
        SetPrevious { .. } => "(set the previous objects)".into(),
        ToGraveyard { what } => format!("put {what:?} into the graveyard"),
        ChooseOne { who, options, .. } => format!(
            "{who:?} chooses one: {}",
            options
                .iter()
                .map(|o| o.0.clone())
                .collect::<Vec<_>>()
                .join(" / ")
        ),
        ChooseCards {
            who,
            zone,
            n,
            random,
            each_type,
            ..
        } => {
            if !each_type.is_empty() {
                format!("{who:?} chooses one of each of {each_type:?} in {zone}")
            } else if *random {
                format!("choose {} card(s) in {zone} at random", amt(n))
            } else {
                format!("{who:?} chooses {} card(s) in {zone}", amt(n))
            }
        }
    }
}

/// Shift target indices in effects by `k` (used when merging separately parsed lines).
pub fn offset_targets(effs: &mut [Effect], k: u8) {
    if k == 0 {
        return;
    }
    fn obj(o: &mut ObjRef, k: u8) {
        if let ObjRef::Target(i) = o {
            *i += k;
        }
    }
    fn pl(p: &mut PlayerRef, k: u8) {
        if let PlayerRef::Target(i) = p {
            *i += k;
        }
    }
    for e in effs.iter_mut() {
        use Effect::*;
        match e {
            Draw { who, .. }
            | Discard { who, .. }
            | DiscardSelected { who, .. }
            | TakeFromZone { who, .. }
            | RevealFromHand { who, .. }
            | GainLife { who, .. }
            | LoseLife { who, .. }
            | DamagePlayers { who, .. }
            | Sacrifice { who, .. }
            | Mill { who, .. }
            | DigEx { who, .. }
            | SearchEx { who, .. }
            | Search { who, .. } => pl(who, k),
            MoveTo { what, .. } => obj(what, k),
            CastFromEffect { what: Some(w), .. } => obj(w, k),
            DamageDivided { first: target, .. }
            | DamageTarget { target, .. }
            | PreventNext { target, .. }
            | CounterSpell { target, .. }
            | ReturnFromGraveyard { target, .. } => *target += k,
            ExileGraveyard { who } | MoveAllFromGraveyard { who, .. } => pl(who, k),
            Destroy { what }
            | Exile { what }
            | Bounce { what }
            | Tap { what }
            | Untap { what }
            | AddCounters { what, .. }
            | Pump { what, .. }
            | ReturnToBattlefield { what, .. }
            | Animate { what, .. }
            | Regenerate { what }
            | CopyToken { what, .. }
            | CopySpell { what, .. }
            | ExileLinked { what }
            | GainProtection { what, .. }
            | SkipNextUntap { what }
            | LoseKeywords { what, .. }
            | GainControl { what, .. }
            | PutOnLibrary { what, .. }
            | SacrificeObj { what }
            | AtEndStep { what, .. }
            | AddNamedCounters { what, .. }
            | ToGraveyard { what } => obj(what, k),
            PumpBy {
                what,
                power,
                toughness,
                ..
            } => {
                obj(what, k);
                for a in [power, toughness] {
                    if let Amount::TargetPower(i)
                    | Amount::TargetManaValue(i)
                    | Amount::TargetToughness(i) = a
                    {
                        *i += k;
                    }
                }
            }
            TempStatic {
                remember: Some(what),
                ..
            } => obj(what, k),
            If {
                effects, otherwise, ..
            }
            | FlipCoin {
                win: effects,
                lose: otherwise,
            } => {
                offset_targets(effects, k);
                offset_targets(otherwise, k);
            }
            May { effects } | ForEachPlayer { effects, .. } => offset_targets(effects, k),
            Fight { a, b } => {
                obj(a, k);
                obj(b, k);
            }
            BecomeCopy { what, of, .. } => {
                obj(what, k);
                obj(of, k);
            }
            DamageFrom { from, to, n } => {
                obj(from, k);
                match to {
                    DamageTo::Target(t) => *t += k,
                    DamageTo::Players(p) => pl(p, k),
                    DamageTo::Objects(o) => obj(o, k),
                }
                if let Amount::TargetPower(i)
                | Amount::TargetManaValue(i)
                | Amount::TargetToughness(i) = n
                {
                    *i += k;
                }
            }
            Attach { what, to } => {
                obj(what, k);
                obj(to, k);
            }
            Unless { payer, effects, .. } => {
                pl(payer, k);
                offset_targets(effects, k)
            }
            PayThen { effects, .. } => offset_targets(effects, k),
            AddManaN {
                n: Amount::TargetHandSize(i),
                ..
            } => *i += k,
            UnlessX { payer, effects, .. } => {
                pl(payer, k);
                offset_targets(effects, k)
            }
            RollDice { results, .. } => {
                for r in results.iter_mut() {
                    offset_targets(&mut r.2, k);
                }
            }
            Kw(e) => e.offset_targets(k),
            ChooseOne {
                who,
                options,
                fallback,
                ..
            } => {
                pl(who, k);
                for o in options.iter_mut() {
                    offset_targets(&mut o.1, k);
                }
                offset_targets(fallback, k);
            }
            TwoPiles {
                what,
                chooser,
                chosen,
                unchosen,
            } => {
                obj(what, k);
                pl(chooser, k);
                offset_targets(chosen, k);
                offset_targets(unchosen, k);
            }
            ChooseCards { who, of, .. } => {
                pl(who, k);
                if let Some(o) = of {
                    pl(o, k);
                }
            }
            _ => {}
        }
    }
}
