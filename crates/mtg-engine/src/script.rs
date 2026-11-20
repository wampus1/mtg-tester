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
}

impl Amount {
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
        format!("{}|{:?}/{:?}|{}|{}|{:?}|{}", self.name, self.power, self.toughness, self.type_line, self.colors, self.keywords, self.text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Draw { who: PlayerRef, n: Amount },
    Discard { who: PlayerRef, n: Amount },
    GainLife { who: PlayerRef, n: Amount },
    LoseLife { who: PlayerRef, n: Amount },
    DamageTarget { target: u8, n: Amount },
    DamagePlayers { who: PlayerRef, n: Amount },
    DamageEach { filter: Selector, n: Amount },
    Destroy { what: ObjRef },
    Exile { what: ObjRef },
    Bounce { what: ObjRef },
    Tap { what: ObjRef },
    Untap { what: ObjRef },
    Sacrifice { who: PlayerRef, filter: Selector, n: Amount },
    CounterSpell { target: u8 },
    CreateToken { token: TokenSpec, n: Amount, #[serde(default)] tapped: bool },
    Search { filter: Selector, n: u32, to: SearchDest },
    PutLandFromHand { tapped: bool },
    Scry { n: u32 },
    Surveil { n: u32 },
    Mill { who: PlayerRef, n: Amount },
    AddCounters { what: ObjRef, kind: CounterKind, n: Amount },
    Pump { what: ObjRef, power: i32, toughness: i32, #[serde(default)] keywords: Vec<Keyword> },
    AddMana { produce: Vec<ManaType>, #[serde(default)] any_color: u32 },
    ExtraLandPlays { n: u32 },
    ReturnFromGraveyard { target: u8, to: SearchDest },
    /// Draw then put N cards from hand on top of library (Brainstorm-style).
    PutFromHandOnTop { n: u32 },
    /// "You may" wrapper.
    May { effects: Vec<Effect> },
    /// Look at the top N cards, put up to `take` matching cards into your hand, the rest on the
    /// bottom (or into the graveyard).
    Dig { n: u32, take: u32, filter: Selector, rest_to_graveyard: bool },
    /// Return N permanents you control matching the selector to their owner's hand (you choose).
    ReturnChosen { filter: Selector, n: u32 },
    /// Put N counters of a named kind on objects (charge, quest, ...).
    AddNamedCounters { what: ObjRef, counter: String, n: Amount },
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
}

/// A condition checked on the battlefield from the controller's point of view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    /// The number of permanents matching the selector is within [min, max].
    Present { filter: Selector, min: u32, #[serde(default, skip_serializing_if = "Option::is_none")] max: Option<u32> },
    /// It is the controller's turn.
    YourTurn,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CostDef {
    pub mana: Option<ManaCost>,
    pub tap: bool,
    pub sacrifice_self: bool,
    pub pay_life: u32,
    pub discard_self: bool,
    /// Tap N untapped permanents you control matching the selector (not {T}).
    pub tap_others: Option<(u32, Selector)>,
    /// Sacrifice N other permanents you control matching the selector.
    pub sacrifice_other: Option<(u32, Selector)>,
    /// Planeswalker loyalty cost: +N or -N loyalty counters (once per turn, sorcery speed).
    pub loyalty: Option<i32>,
    /// Discard N cards (any) as a cost.
    pub discard_cards: u32,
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
}

/// Human-readable text for an effect (used for explanations and round-trip checks).
pub fn describe(e: &Effect) -> String {
    use Effect::*;
    let amt = |a: &Amount| match a {
        Amount::N(n) => n.to_string(),
        Amount::X => "X".into(),
        Amount::Count(_) => "a count".into(),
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
        Sacrifice { who, n, .. } => format!("{who:?} sacrifices {}", amt(n)),
        CounterSpell { target } => format!("counter target spell {target}"),
        CreateToken { token, n, .. } => format!("create {} {} token(s)", amt(n), token.name),
        Search { n, to, .. } => format!("search for {n} card(s) to {to:?}"),
        PutLandFromHand { .. } => "put a land from hand onto the battlefield".into(),
        Scry { n } => format!("scry {n}"),
        Surveil { n } => format!("surveil {n}"),
        Mill { who, n } => format!("{who:?} mills {}", amt(n)),
        AddCounters { what, kind, n } => format!("put {} {kind:?} counter(s) on {what:?}", amt(n)),
        Pump { what, power, toughness, .. } => format!("{what:?} gets {power:+}/{toughness:+} until end of turn"),
        AddMana { produce, any_color } => format!("add {:?} + {any_color} of any color", produce),
        ExtraLandPlays { n } => format!("play {n} additional land(s) this turn"),
        ReturnFromGraveyard { to, .. } => format!("return target card from graveyard to {to:?}"),
        PutFromHandOnTop { n } => format!("put {n} card(s) from hand on top"),
        May { effects } => format!("may: {}", effects.iter().map(describe).collect::<Vec<_>>().join(", ")),
        Dig { n, take, .. } => format!("look at the top {n}, take up to {take}"),
        ReturnChosen { n, .. } => format!("return {n} permanent(s) you control to hand"),
        AddNamedCounters { what, counter, n } => format!("put {} {counter} counter(s) on {what:?}", amt(n)),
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
            Draw { who, .. } | Discard { who, .. } | GainLife { who, .. } | LoseLife { who, .. } | DamagePlayers { who, .. } | Sacrifice { who, .. } | Mill { who, .. } => pl(who, k),
            DamageTarget { target, .. } | CounterSpell { target } | ReturnFromGraveyard { target, .. } => *target += k,
            Destroy { what } | Exile { what } | Bounce { what } | Tap { what } | Untap { what } | AddCounters { what, .. } | Pump { what, .. } | AddNamedCounters { what, .. } => obj(what, k),
            May { effects } => offset_targets(effects, k),
            _ => {}
        }
    }
}
