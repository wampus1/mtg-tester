//! Card behavior compiler v0 (rule-based): turns a canonical [`Card`] into an executable
//! [`CardDef`]. Each oracle line is classified as implemented, approximated (with a declared
//! note) or unparsed (inert). The card's fidelity tier is derived from those statuses.
//!
//! Nothing here names a specific card: every rule matches oracle-text templates.
use crate::mana::{ManaType, ManaTypeSet};
use mtg_cards::{Card, CardType, Colors, Layout, ManaCost, TypeLine};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Tier {
    /// Exact: every rules line maps to tested engine primitives.
    A,
    /// Approximate: simplified in a declared way (see notes).
    B,
    /// Stub: playable as its types, cost and body; some or all abilities are inert.
    C,
    /// Unsupported: the engine cannot represent this card.
    X,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Keyword {
    Flying,
    Reach,
    FirstStrike,
    DoubleStrike,
    Deathtouch,
    Lifelink,
    Trample,
    Menace,
    Vigilance,
    Haste,
    Defender,
    Indestructible,
    Hexproof,
    Shroud,
    Flash,
    Infect,
    Wither,
    CantBeBlocked,
    DoesntUntap,
    Changeling,
    CantBlock,
    Fear,
    Intimidate,
    Shadow,
    Horsemanship,
    Skulk,
    Swampwalk,
    Islandwalk,
    Forestwalk,
    Mountainwalk,
    Plainswalk,
    Exalted,
    ProtectionFromWhite,
    ProtectionFromBlue,
    ProtectionFromBlack,
    ProtectionFromRed,
    ProtectionFromGreen,
}

impl Keyword {
    /// Protection keyword for a color.
    pub fn protection_from(c: mtg_cards::Color) -> Keyword {
        match c {
            mtg_cards::Color::W => Keyword::ProtectionFromWhite,
            mtg_cards::Color::U => Keyword::ProtectionFromBlue,
            mtg_cards::Color::B => Keyword::ProtectionFromBlack,
            mtg_cards::Color::R => Keyword::ProtectionFromRed,
            mtg_cards::Color::G => Keyword::ProtectionFromGreen,
        }
    }
    /// Is an object with keywords `kw` protected from a source with colors `c`?
    pub fn protected_from(kw: KeywordSet, c: mtg_cards::Colors) -> bool {
        mtg_cards::Color::ALL
            .iter()
            .any(|col| c.contains(*col) && kw.has(Keyword::protection_from(*col)))
    }
    pub const ALL: [Keyword; 37] = [
        Keyword::Flying,
        Keyword::Reach,
        Keyword::FirstStrike,
        Keyword::DoubleStrike,
        Keyword::Deathtouch,
        Keyword::Lifelink,
        Keyword::Trample,
        Keyword::Menace,
        Keyword::Vigilance,
        Keyword::Haste,
        Keyword::Defender,
        Keyword::Indestructible,
        Keyword::Hexproof,
        Keyword::Shroud,
        Keyword::Flash,
        Keyword::Infect,
        Keyword::Wither,
        Keyword::CantBeBlocked,
        Keyword::DoesntUntap,
        Keyword::Changeling,
        Keyword::CantBlock,
        Keyword::Fear,
        Keyword::Intimidate,
        Keyword::Shadow,
        Keyword::Horsemanship,
        Keyword::Skulk,
        Keyword::Swampwalk,
        Keyword::Islandwalk,
        Keyword::Forestwalk,
        Keyword::Mountainwalk,
        Keyword::Plainswalk,
        Keyword::Exalted,
        Keyword::ProtectionFromWhite,
        Keyword::ProtectionFromBlue,
        Keyword::ProtectionFromBlack,
        Keyword::ProtectionFromRed,
        Keyword::ProtectionFromGreen,
    ];
    pub fn parse(s: &str) -> Option<Keyword> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "flying" => Keyword::Flying,
            "reach" => Keyword::Reach,
            "first strike" => Keyword::FirstStrike,
            "double strike" => Keyword::DoubleStrike,
            "deathtouch" => Keyword::Deathtouch,
            "lifelink" => Keyword::Lifelink,
            "trample" => Keyword::Trample,
            "menace" => Keyword::Menace,
            "vigilance" => Keyword::Vigilance,
            "haste" => Keyword::Haste,
            "defender" => Keyword::Defender,
            "indestructible" => Keyword::Indestructible,
            "hexproof" => Keyword::Hexproof,
            "shroud" => Keyword::Shroud,
            "flash" => Keyword::Flash,
            "infect" => Keyword::Infect,
            "wither" => Keyword::Wither,
            "changeling" => Keyword::Changeling,
            "fear" => Keyword::Fear,
            "intimidate" => Keyword::Intimidate,
            "shadow" => Keyword::Shadow,
            "horsemanship" => Keyword::Horsemanship,
            "skulk" => Keyword::Skulk,
            "swampwalk" | "landwalk:swamp" => Keyword::Swampwalk,
            "islandwalk" | "landwalk:island" => Keyword::Islandwalk,
            "forestwalk" | "landwalk:forest" => Keyword::Forestwalk,
            "mountainwalk" | "landwalk:mountain" => Keyword::Mountainwalk,
            "plainswalk" | "landwalk:plains" => Keyword::Plainswalk,
            "exalted" => Keyword::Exalted,
            "protection from white" => Keyword::ProtectionFromWhite,
            "protection from blue" => Keyword::ProtectionFromBlue,
            "protection from black" => Keyword::ProtectionFromBlack,
            "protection from red" => Keyword::ProtectionFromRed,
            "protection from green" => Keyword::ProtectionFromGreen,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct KeywordSet(pub u64);
impl KeywordSet {
    pub fn has(self, k: Keyword) -> bool {
        self.0 & (1u64 << k as u32) != 0
    }
    pub fn insert(&mut self, k: Keyword) {
        self.0 |= 1u64 << k as u32;
    }
    pub fn union(self, o: KeywordSet) -> KeywordSet {
        KeywordSet(self.0 | o.0)
    }
    pub fn iter(self) -> impl Iterator<Item = Keyword> {
        Keyword::ALL.into_iter().filter(move |k| self.has(*k))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Eq)]
pub enum ManaProd {
    /// Fixed units, e.g. {C}{C}.
    Fixed(Vec<ManaType>),
    /// One unit of one of these types.
    OneOf(ManaTypeSet),
    /// N units of a single chosen color.
    AnyOneColor(u32),
    /// N units, each any color.
    AnyCombination(u32),
    /// One unit of a color in the controller's commander color identity (colorless if none).
    CommanderIdentity,
    /// One unit of the color chosen for the source as it entered.
    ChosenColor,
    /// One unit of one of these types or the source's chosen color ("{U} or one mana of the
    /// chosen color").
    OneOfOrChosen(ManaTypeSet),
    /// N units, each one of these types ("two mana in any combination of {U}, {B} and/or {R}").
    CombinationOf(ManaTypeSet, u32),
    /// One unit of any type (or, without `colorless`, any color) that a matching land could
    /// produce (Exotic Orchard, Reflecting Pool).
    Reflect {
        lands: crate::script::Selector,
        #[serde(default)]
        colorless: bool,
    },
}

/// A mana ability's side effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Eq)]
pub enum ManaSide {
    GainLife(i32),
    /// Put N counters of this (Forge) kind on the source.
    SelfCounters(String, i32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Eq)]
pub struct ManaAbilityDef {
    pub tap: bool,
    pub life: u32,
    pub prod: ManaProd,
    /// Sacrifice the source as part of the cost (Treasure).
    #[serde(default)]
    pub sacrifice: bool,
    /// "Tap an untapped artifact you control: Add {U}": the cost taps other permanents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tap_others: Option<(u32, crate::script::Selector)>,
    /// Side effects when the ability is activated ("Add {C}. You gain 1 life.").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub side: Vec<ManaSide>,
    /// "Sacrifice a creature: Add {C}{C}": the cost sacrifices another permanent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sacrifice_other: Option<crate::script::Selector>,
    /// Generic mana the ability costs ("{1}, {T}: Add {U}{B}").
    #[serde(default)]
    pub input_generic: u32,
    /// The ability can be activated only while this holds (metalcraft, "if you control 5+ lands").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<crate::script::Condition>,
    /// The production is multiplied by a count ("Add {G} for each Elf you control").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<ManaScale>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Eq)]
pub enum ManaScale {
    /// Number of permanents matching the selector.
    Count(crate::script::Selector),
    /// Number of counters of this kind on the source.
    CountersOnSelf(String),
}

impl ManaProd {
    /// The production repeated `n` times (one unit becomes n units).
    pub fn scaled(&self, n: u32) -> ManaProd {
        match self {
            ManaProd::Fixed(v) => ManaProd::Fixed((0..n).flat_map(|_| v.iter().copied()).collect()),
            ManaProd::OneOf(_) => ManaProd::AnyOneColor(n),
            ManaProd::AnyOneColor(k) => ManaProd::AnyOneColor(k * n),
            ManaProd::AnyCombination(k) => ManaProd::AnyCombination(k * n),
            ManaProd::CommanderIdentity
            | ManaProd::ChosenColor
            | ManaProd::OneOfOrChosen(_)
            | ManaProd::Reflect { .. } => ManaProd::AnyOneColor(n),
            ManaProd::CombinationOf(s, k) => ManaProd::CombinationOf(*s, k * n),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Filter {
    pub types: Vec<CardType>,
    pub subtypes: Vec<String>,
    /// Must be controlled by the source's controller.
    pub you_control: bool,
    /// Excludes the source itself.
    pub other: bool,
    /// A richer filter (e.g. "Enchant creature an opponent controls"), checked in addition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sel: Option<crate::script::Selector>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Eq)]
pub enum StaticDef {
    /// Bonus to the object this permanent is attached to (Equipment, Auras).
    Attached {
        power: i32,
        toughness: i32,
        keywords: KeywordSet,
    },
    /// Bonus to every permanent matching a filter.
    Anthem {
        filter: Filter,
        power: i32,
        toughness: i32,
        keywords: KeywordSet,
    },
    /// A static that applies only while a condition holds ("as long as ...").
    Conditional {
        condition: crate::script::Condition,
        inner: Box<StaticDef>,
    },
    /// Permanents you control matching the selector have an extra mana ability.
    GrantMana {
        filter: crate::script::Selector,
        ability: ManaAbilityDef,
    },
    /// You have no maximum hand size.
    NoMaxHandSize,
    /// "Enchanted creature is a 3/3 green Elk creature and loses all other abilities": sets
    /// types, base power/toughness, colors and keywords (layers 4-7b), optionally removing all
    /// other abilities. `remove_abilities` is only used with SelfOnly/Attached scopes.
    Becomes {
        scope: BuffScope,
        #[serde(default)]
        types: Vec<CardType>,
        #[serde(default)]
        subtypes: Vec<String>,
        #[serde(default)]
        remove_card_types: bool,
        #[serde(default)]
        remove_creature_types: bool,
        #[serde(default)]
        remove_land_types: bool,
        #[serde(default)]
        power: Option<i32>,
        #[serde(default)]
        toughness: Option<i32>,
        #[serde(default)]
        colors: Option<Colors>,
        #[serde(default)]
        remove_abilities: bool,
        #[serde(default)]
        keywords: KeywordSet,
    },
    /// Creatures in scope attack each combat if able.
    MustAttack(BuffScope),
    /// Permanents in scope have this activated ability ("equipped creature has '{T}: ...'").
    GrantAbility {
        scope: BuffScope,
        ability: Box<crate::script::AbilityDef>,
    },
    /// Permanents in scope don't untap during their controller's untap step.
    NoUntap(BuffScope),
    /// A triggered ability of a temporary effect itself ("until end of turn, whenever ...").
    EffectTrigger(Box<crate::script::TriggerDef>),
    /// "Whenever enchanted land / a land you control is tapped for mana, add an additional ..."
    /// (Wild Growth, Mana Flare): extra output on the tapped permanent's mana abilities.
    ManaBoost {
        /// Applies to the permanent this is attached to (otherwise to matching permanents).
        attached: bool,
        filter: crate::script::Selector,
        /// Only when the source's controller taps (otherwise any player).
        you_only: bool,
        /// "G" etc.: fixed extra units; "chosen": the source's chosen color; "same": one more
        /// of the type the permanent produced.
        extra: String,
    },
    /// "Creatures can't attack you (or your planeswalkers) unless their controller pays {N}
    /// for each of those creatures" (Ghostly Prison).
    AttackTax {
        n: u32,
        you: bool,
        planeswalkers: bool,
    },
    /// Matching permanents enter the battlefield tapped (from the source controller's view).
    EntersTapped(crate::script::Selector),
    /// Matching players can't cast matching spells (Grand Abolisher, Rule of Law).
    CantCast {
        filter: crate::script::Selector,
        /// Who is restricted, relative to the source's controller.
        caster: crate::script::Who,
        /// Only during the source controller's turn.
        #[serde(default)]
        your_turn: bool,
        /// Only while it is not the caster's turn.
        #[serde(default)]
        not_own_turn: bool,
        /// "Can't cast more than N spells each turn."
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// "If a permanent entering causes a triggered ability of a permanent you control to
    /// trigger, that ability triggers an additional time" (Panharmonicon).
    ExtraTrigger {
        /// The entering permanent.
        cause: crate::script::Selector,
        /// The permanent whose ability triggers.
        by: crate::script::Selector,
    },
    /// "You may cast matching spells as though they had flash."
    FlashFor(crate::script::Selector),
    /// "You may play N additional lands on each of your turns" (`all`: each player may).
    ExtraLandPlays {
        n: u32,
        #[serde(default)]
        all: bool,
    },
    /// You may play lands / cast spells from another zone (Crucible of Worlds, Courser of Kruphix).
    MayPlayFrom {
        /// "graveyard" or "library_top".
        zone: String,
        lands: bool,
        /// Spells you may cast from there (None: no spells).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spells: Option<crate::script::Selector>,
    },
    /// Damage replacement: damage from matching sources to matching recipients is prevented,
    /// doubled or increased. Selectors and player relations are from the source controller's view.
    DamageMod {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<crate::script::Selector>,
        /// Players the damage may be dealt to: None = no players; Some(None) = any player.
        #[serde(default)]
        to_players: Option<Option<crate::script::Who>>,
        /// Objects the damage may be dealt to (None = no objects).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_objects: Option<crate::script::Selector>,
        /// Only combat (Some(true)) / only noncombat (Some(false)) damage.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combat: Option<bool>,
        /// "prevent" | "double" | "plus:N"
        kind: String,
    },
    /// Token or counter replacement ("twice that many tokens", "that many plus one counters").
    /// The filter matches the token / the permanent getting counters, from the source
    /// controller's view.
    QuantityMod {
        tokens: bool,
        filter: crate::script::Selector,
        /// Counter kind (Forge name, e.g. "P1P1"); None = any kind.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counter: Option<String>,
        /// "double" | "triple" | "plus:N"
        kind: String,
    },
    /// Permanents in scope have this triggered ability ("equipped creature has 'whenever ...'").
    GrantTrigger {
        scope: BuffScope,
        trigger: Box<crate::script::TriggerDef>,
    },
    /// Permanents in scope gain card types and subtypes ("each land is a Forest";
    /// `all_basic_land_types`: every basic land type).
    AddTypes {
        scope: BuffScope,
        types: Vec<mtg_cards::CardType>,
        subtypes: Vec<String>,
        #[serde(default)]
        all_basic_land_types: bool,
    },
    /// Combat restriction: creatures matching `attacker` can't be blocked by creatures matching
    /// `blocker` (None: by any creature). Selectors are relative to the source.
    CantBlockBy {
        attacker: crate::script::Selector,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocker: Option<crate::script::Selector>,
    },
    /// Creatures in scope can't attack and/or can't block.
    Restrict {
        scope: BuffScope,
        cant_attack: bool,
        cant_block: bool,
    },
    /// General P/T and keyword bonus: scope, computed amounts (N, counts, counters on source).
    Buff {
        scope: BuffScope,
        power: crate::script::Amount,
        toughness: crate::script::Amount,
        #[serde(default)]
        negate: (bool, bool),
        keywords: KeywordSet,
    },
    /// Static abilities of keyword / replacement mechanics (see `kwext`).
    Kw(crate::kwext::KwStatic),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Eq)]
pub enum BuffScope {
    /// The source itself.
    SelfOnly,
    /// The permanent the source is attached to.
    Attached,
    /// Permanents matching the selector (from the source controller's point of view; printed
    /// characteristics).
    Matching(crate::script::Selector),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ActivatedDef {
    /// Attach to target creature you control; sorcery speed.
    Equip { cost: ManaCost },
    /// Generic activated ability from the DSL.
    Ability(crate::script::AbilityDef),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineStatus {
    Implemented,
    Approximated(String),
    Unparsed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineReport {
    pub text: String,
    pub status: LineStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FaceDef {
    pub name: String,
    pub mana_cost: ManaCost,
    pub type_line: TypeLine,
    pub colors: Colors,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub loyalty: Option<i32>,
    pub defense: Option<i32>,
    pub keywords: KeywordSet,
    pub mana_abilities: Vec<ManaAbilityDef>,
    pub statics: Vec<StaticDef>,
    pub activated: Vec<ActivatedDef>,
    pub enters_tapped: bool,
    pub enchant: Option<Filter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spell: Option<crate::script::SpellDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<crate::script::TriggerDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cost_reductions: Vec<crate::script::CostReduction>,
    /// Characteristic-defining P/T: each equal to the number of matching permanents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cda_count: Option<crate::script::Selector>,
    /// The CDA sets power only (toughness is printed).
    #[serde(default)]
    pub cda_power_only: bool,
    /// "+1/+1 for each matching permanent".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pump_per: Option<crate::script::Selector>,
    #[serde(default)]
    pub etb_plus_counters: i32,
    /// "As this enters, choose a creature type" ("type") or "a color" ("color").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etb_choose: Option<String>,
    /// "You may have this enter as a copy of a permanent matching the selector."
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etb_clone: Option<crate::script::Selector>,
    /// Exceptions to that copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etb_clone_mods: Option<crate::script::CopyMods>,
    /// "This spell can't be countered."
    #[serde(default)]
    pub cant_be_countered: bool,
    /// Convoke: creatures you tap help pay (each pays {1} or one mana of its color).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub convoke: bool,
    /// Saga: number of chapters (0 = not a saga).
    #[serde(default)]
    pub saga_chapters: u8,
    /// Other counters the permanent enters with: (counter name, fixed amount, plus X paid).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub etb_counters: Vec<(String, i32, bool)>,
    #[serde(default)]
    pub must_attack: bool,
    /// Flashback cost: may be cast from the graveyard for this cost, then exiled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flashback: Option<ManaCost>,
    /// Madness cost (cast from exile right after being discarded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub madness: Option<ManaCost>,
    /// Alternative costs (overload, free-if-commander spells).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alt_costs: Vec<crate::script::AltCost>,
    /// Mandatory additional costs of casting this spell (mana part unused): "as an additional
    /// cost to cast this spell, sacrifice a creature / discard a card / pay N life".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_cost: Option<crate::script::AltCost>,
    /// Keyword / replacement mechanics (see `kwext`).
    #[serde(default)]
    pub kx: crate::kwext::FaceExt,
    pub lines: Vec<LineReport>,
}

impl FaceDef {
    pub fn is(&self, t: CardType) -> bool {
        self.type_line.has(t)
    }
    pub fn is_permanent(&self) -> bool {
        self.type_line.is_permanent()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardDef {
    pub oracle_id: String,
    pub name: String,
    pub layout: Layout,
    pub faces: Vec<FaceDef>,
    pub color_identity: Colors,
    pub tier: Tier,
    pub notes: Vec<String>,
    pub tags: Vec<String>,
    pub is_token: bool,
    /// Script source: "parser-v0", or "override:<file>" for manual scripts.
    pub script: String,
}

impl CardDef {
    pub fn front(&self) -> &FaceDef {
        &self.faces[0]
    }
    /// Faces that can be cast/played from hand.
    pub fn playable_faces(&self) -> Vec<u8> {
        match self.layout {
            Layout::ModalDfc => (0..self.faces.len() as u8).collect(),
            _ => vec![0],
        }
    }
}

pub const COMPILER_VERSION: &str = "parser-v1";

static REMINDER: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s*\([^)]*\)").unwrap());
static SELF_REF: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\bthis (creature|artifact|land|enchantment|equipment|aura|permanent|vehicle|planeswalker|card|spell|token)\b").unwrap()
});
static MANA_LINE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^\{T\}(?:, pay (\d+) life)?: add (.+?)\.(\s*~ deals 1 damage to you\.)?$")
        .unwrap()
});
static SYM: Lazy<Regex> = Lazy::new(|| Regex::new(r"\{([WUBRGC])\}").unwrap());
static FIXED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(\{[WUBRGC]\})+$").unwrap());
static ONE_OF: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^(\{[WUBRGC]\})(?:, (\{[WUBRGC]\}))*,? or (\{[WUBRGC]\})$").unwrap());
static ETB_TAPPED: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^~ enters( the battlefield)? tapped\.$").unwrap());
static ETB_TAPPED_UNLESS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^~ enters( the battlefield)? tapped unless .*\.$|^as ~ enters, you may pay \d+ life\. if you don't, it enters tapped\.$").unwrap()
});
static DOESNT_UNTAP: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^~ doesn't untap during your untap step\.$").unwrap());
static ATTACHED_PT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(equipped|enchanted) creature gets ([+-]\d+)/([+-]\d+)(?: and has (.+))?\.$")
        .unwrap()
});
static ATTACHED_KW: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^(equipped|enchanted) creature has (.+)\.$").unwrap());
static ANTHEM: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(other )?((?:[a-z]+ )*?)creatures you control get ([+-]\d+)/([+-]\d+)(?: and have (.+))?\.$").unwrap()
});
static ANTHEM_KW: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(other )?((?:[a-z]+ )*?)creatures you control have (.+)\.$").unwrap()
});
static EQUIP: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^equip (\{[^}]+\})+$").unwrap());
static ENCHANT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^enchant (creature|land|artifact|enchantment|permanent|planeswalker|creature you control|land you control|artifact or creature)$").unwrap()
});
static DECKBUILD_KW: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(partner( with .+)?|partner—.+|friends forever|choose a background|doctor's companion)$").unwrap()
});

fn n_word(w: &str) -> Option<u32> {
    match w.to_ascii_lowercase().as_str() {
        "one" => Some(1),
        "two" => Some(2),
        "three" => Some(3),
        "four" => Some(4),
        "five" => Some(5),
        _ => w.parse().ok(),
    }
}

fn parse_mana_body(body: &str) -> Option<(ManaProd, Option<String>)> {
    let b = body.trim();
    let lower = b.to_ascii_lowercase();
    if FIXED.is_match(b) {
        let v = SYM
            .captures_iter(b)
            .map(|c| ManaType::from_letter(&c[1]).unwrap())
            .collect();
        return Some((ManaProd::Fixed(v), None));
    }
    if ONE_OF.is_match(b) {
        let v: Vec<ManaType> = SYM
            .captures_iter(b)
            .map(|c| ManaType::from_letter(&c[1]).unwrap())
            .collect();
        return Some((ManaProd::OneOf(ManaTypeSet::of(&v)), None));
    }
    if lower == "one mana of any color" {
        return Some((ManaProd::OneOf(ManaTypeSet::of(&ManaType::COLORS)), None));
    }
    if lower == "one mana of any color in your commander's color identity" {
        return Some((ManaProd::CommanderIdentity, None));
    }
    if lower == "one mana of any type that a land an opponent controls could produce"
        || lower == "one mana of any color that a land an opponent controls could produce"
    {
        return Some((
            ManaProd::OneOf(ManaTypeSet::of(&ManaType::COLORS)),
            Some("assumes opponents' lands can produce every color".into()),
        ));
    }
    static ONE_COLOR: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^(two|three|four|five) mana of any one color$").unwrap());
    static COMBO: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"^(two|three|four|five) mana in any combination of colors$").unwrap()
    });
    if let Some(c) = ONE_COLOR.captures(&lower) {
        return Some((ManaProd::AnyOneColor(n_word(&c[1])?), None));
    }
    if let Some(c) = COMBO.captures(&lower) {
        return Some((ManaProd::AnyCombination(n_word(&c[1])?), None));
    }
    None
}

/// Parse a keyword list like "Flying, first strike, and lifelink" or "flying and vigilance".
fn parse_keyword_list(s: &str) -> Option<KeywordSet> {
    let norm = s.replace(", and ", ", ").replace(" and ", ", ");
    let mut set = KeywordSet::default();
    for part in norm.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if p.eq_ignore_ascii_case("can't be blocked") {
            set.insert(Keyword::CantBeBlocked);
            continue;
        }
        set.insert(Keyword::parse(p)?);
    }
    Some(set)
}

fn parse_filter(words: &str, other: bool) -> Option<Filter> {
    let mut f = Filter {
        you_control: true,
        other,
        ..Default::default()
    };
    f.types.push(CardType::Creature);
    for w in words.split_whitespace() {
        let wl = w.to_ascii_lowercase();
        match wl.as_str() {
            "artifact" => f.types.push(CardType::Artifact),
            "enchantment" => f.types.push(CardType::Enchantment),
            "legendary" | "nontoken" | "token" | "attacking" | "blocking" | "tapped"
            | "untapped" | "white" | "blue" | "black" | "red" | "green" | "colorless"
            | "multicolored" | "commander" | "historic" | "modified" | "outlaw" | "snow" => {
                return None
            }
            _ => {
                let mut c = w.chars();
                let cap: String = c
                    .next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default();
                f.subtypes.push(cap);
            }
        }
    }
    Some(f)
}

use crate::parser::Parsed;

/// v0 templates: keywords, simple mana abilities, enters tapped, attach/anthem statics, equip, enchant.
pub(crate) fn parse_line_v0(line: &str) -> Option<Vec<Parsed>> {
    let l = line.trim();
    if let Some(c) = MANA_LINE.captures(l) {
        let life: u32 = c
            .get(1)
            .map(|m| m.as_str().parse().unwrap_or(0))
            .unwrap_or(0);
        let (prod, mut note) = parse_mana_body(&c[2])?;
        let pain = c.get(3).is_some();
        if pain && note.is_none() {
            note = Some("1 damage to you modeled as paying 1 life".into());
        }
        return Some(vec![Parsed::Mana(
            ManaAbilityDef {
                tap: true,
                life: life + pain as u32,
                prod,
                sacrifice: false,
                tap_others: None,
                sacrifice_other: None,
                side: vec![],
                input_generic: 0,
                condition: None,
                scale: None,
            },
            note,
        )]);
    }
    if ETB_TAPPED.is_match(l) {
        return Some(vec![Parsed::EntersTapped(None)]);
    }
    if ETB_TAPPED_UNLESS.is_match(l) {
        return Some(vec![Parsed::EntersTapped(Some(
            "conditional 'enters tapped': always enters tapped".into(),
        ))]);
    }
    if DOESNT_UNTAP.is_match(l) {
        let mut k = KeywordSet::default();
        k.insert(Keyword::DoesntUntap);
        return Some(vec![Parsed::Keywords(k)]);
    }
    if let Some(c) = ATTACHED_PT.captures(l) {
        let kw = match c.get(4) {
            Some(m) => parse_keyword_list(m.as_str())?,
            None => KeywordSet::default(),
        };
        return Some(vec![Parsed::Static(StaticDef::Attached {
            power: c[2].parse().ok()?,
            toughness: c[3].parse().ok()?,
            keywords: kw,
        })]);
    }
    if let Some(c) = ATTACHED_KW.captures(l) {
        let kw = parse_keyword_list(&c[2])?;
        return Some(vec![Parsed::Static(StaticDef::Attached {
            power: 0,
            toughness: 0,
            keywords: kw,
        })]);
    }
    if let Some(c) = ANTHEM.captures(l) {
        let filter = parse_filter(
            c.get(2).map(|m| m.as_str()).unwrap_or(""),
            c.get(1).is_some(),
        )?;
        let kw = match c.get(5) {
            Some(m) => parse_keyword_list(m.as_str())?,
            None => KeywordSet::default(),
        };
        return Some(vec![Parsed::Static(StaticDef::Anthem {
            filter,
            power: c[3].parse().ok()?,
            toughness: c[4].parse().ok()?,
            keywords: kw,
        })]);
    }
    if let Some(c) = ANTHEM_KW.captures(l) {
        let filter = parse_filter(
            c.get(2).map(|m| m.as_str()).unwrap_or(""),
            c.get(1).is_some(),
        )?;
        let kw = parse_keyword_list(&c[3])?;
        return Some(vec![Parsed::Static(StaticDef::Anthem {
            filter,
            power: 0,
            toughness: 0,
            keywords: kw,
        })]);
    }
    // Keyword lines: comma/semicolon-separated items, each a known keyword or parameterized keyword.
    let mut out = vec![];
    for part in l.split([',', ';']) {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if let Some(k) = Keyword::parse(p) {
            let mut s = KeywordSet::default();
            s.insert(k);
            out.push(Parsed::Keywords(s));
        } else if EQUIP.is_match(p) {
            let cost = ManaCost::parse(p[5..].trim()).ok()?;
            out.push(Parsed::Equip(cost));
        } else if let Some(c) = ENCHANT.captures(p) {
            let what = c[1].to_ascii_lowercase();
            let mut f = Filter::default();
            for w in what.split_whitespace() {
                match w {
                    "creature" => f.types.push(CardType::Creature),
                    "land" => f.types.push(CardType::Land),
                    "artifact" => f.types.push(CardType::Artifact),
                    "enchantment" => f.types.push(CardType::Enchantment),
                    "planeswalker" => f.types.push(CardType::Planeswalker),
                    "control" => f.you_control = true,
                    _ => {}
                }
            }
            out.push(Parsed::Enchant(f));
        } else if DECKBUILD_KW.is_match(p) {
            out.push(Parsed::DeckBuilding);
        } else if p.to_ascii_lowercase().starts_with("ward") {
            out.push(Parsed::Approx("ward is not enforced".into()));
        } else {
            return None;
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn parse_pt(s: &Option<String>) -> (Option<i32>, bool) {
    match s {
        None => (None, true),
        Some(x) => match x.parse::<i32>() {
            Ok(v) => (Some(v), true),
            Err(_) => (Some(0), false),
        },
    }
}

fn compile_face(card: &Card, fi: usize, notes: &mut Vec<String>) -> FaceDef {
    let f = &card.faces[fi];
    let mut text = REMINDER.replace_all(&f.oracle_text, "").to_string();
    for nm in [&f.name, &card.name] {
        if !nm.is_empty() {
            text = text.replace(nm.as_str(), "~");
        }
    }
    // Legendary short names ("Urza" for "Urza, Lord High Artificer").
    if let Some((short, _)) = f.name.split_once(',') {
        text = text.replace(short, "~");
    }
    text = SELF_REF.replace_all(&text, "~").to_string();
    let mut fd = FaceDef {
        name: f.name.clone(),
        mana_cost: f.mana_cost.clone(),
        type_line: f.type_line.clone(),
        colors: f.colors,
        power: None,
        toughness: None,
        loyalty: f.loyalty.as_ref().and_then(|x| x.parse().ok()),
        defense: f.defense.as_ref().and_then(|x| x.parse().ok()),
        keywords: KeywordSet::default(),
        mana_abilities: vec![],
        statics: vec![],
        activated: vec![],
        enters_tapped: false,
        enchant: None,
        spell: None,
        triggers: vec![],
        cost_reductions: vec![],
        cda_count: None,
        cda_power_only: false,
        pump_per: None,
        etb_plus_counters: 0,
        etb_counters: vec![],
        saga_chapters: 0,
        etb_choose: None,
        cant_be_countered: false,
        convoke: false,
        etb_clone: None,
        etb_clone_mods: None,
        must_attack: false,
        flashback: None,
        madness: None,
        alt_costs: vec![],
        extra_cost: None,
        kx: Default::default(),
        lines: vec![],
    };
    let (p, pok) = parse_pt(&f.power);
    let (t, tok) = parse_pt(&f.toughness);
    fd.power = p;
    fd.toughness = t;
    if !(pok && tok) {
        notes.push(format!(
            "{}: characteristic-defining power/toughness ({}/{}) not implemented; treated as 0",
            f.name,
            f.power.clone().unwrap_or_default(),
            f.toughness.clone().unwrap_or_default()
        ));
        fd.lines.push(LineReport {
            text: format!(
                "P/T {}/{}",
                f.power.clone().unwrap_or_default(),
                f.toughness.clone().unwrap_or_default()
            ),
            status: LineStatus::Unparsed,
        });
    }
    // Intrinsic mana abilities from basic land types.
    if fd.type_line.has(CardType::Land) {
        let mut types = vec![];
        for c in mtg_cards::Color::ALL {
            if fd.type_line.has_sub(c.basic_land_type()) {
                types.push(ManaType::from_color(c));
            }
        }
        if !types.is_empty() {
            let prod = if types.len() == 1 {
                ManaProd::Fixed(types)
            } else {
                ManaProd::OneOf(ManaTypeSet::of(&types))
            };
            fd.mana_abilities.push(ManaAbilityDef {
                tap: true,
                life: 0,
                prod,
                sacrifice: false,
                tap_others: None,
                sacrifice_other: None,
                side: vec![],
                input_generic: 0,
                condition: None,
                scale: None,
            });
        }
    }
    let is_spell_face = fd.type_line.has(CardType::Instant) || fd.type_line.has(CardType::Sorcery);
    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let lower = line.to_lowercase();
        // Modal spells: "Choose one —" followed by "• mode" lines.
        if is_spell_face
            && (lower == "choose one —"
                || lower == "choose one or both —"
                || lower == "choose two —")
        {
            let choose = if lower == "choose two —" { 2 } else { 1 };
            let mut j = i + 1;
            let mut modes = vec![];
            let mut ok = true;
            while j < lines.len() && lines[j].starts_with('•') {
                let m = lines[j].trim_start_matches('•').trim().to_lowercase();
                let mut t = vec![];
                match crate::parser::effects(&m, &mut t) {
                    Some(e) => modes.push((t, e)),
                    None => ok = false,
                }
                j += 1;
            }
            let block: Vec<String> = lines[i..j].iter().map(|s| s.to_string()).collect();
            if ok && !modes.is_empty() {
                let sp = fd.spell.get_or_insert(crate::script::SpellDef {
                    targets: vec![],
                    effects: vec![],
                    modes: vec![],
                    choose: 0,
                });
                sp.modes = modes;
                sp.choose = if lower == "choose one or both —" {
                    1
                } else {
                    choose
                };
                let st = if lower == "choose one or both —" || choose == 2 {
                    LineStatus::Approximated("modal spell: exactly one mode is chosen".into())
                } else {
                    LineStatus::Implemented
                };
                fd.lines.push(LineReport {
                    text: block.join(" "),
                    status: st,
                });
            } else {
                fd.lines.push(LineReport {
                    text: block.join(" "),
                    status: LineStatus::Unparsed,
                });
            }
            i = j;
            continue;
        }
        let parsed = parse_line_v0(line).or_else(|| crate::parser::line(&lower, is_spell_face));
        let status = match parsed {
            None => LineStatus::Unparsed,
            Some(items) => {
                let mut st = LineStatus::Implemented;
                for it in items {
                    match it {
                        Parsed::Keywords(k) => fd.keywords = fd.keywords.union(k),
                        Parsed::Mana(m, note) => {
                            fd.mana_abilities.push(m);
                            if let Some(n) = note {
                                st = LineStatus::Approximated(n);
                            }
                        }
                        Parsed::EntersTapped(note) => {
                            fd.enters_tapped = true;
                            if let Some(n) = note {
                                st = LineStatus::Approximated(n);
                            }
                        }
                        Parsed::Static(s) => fd.statics.push(s),
                        Parsed::Equip(cost) => fd.activated.push(ActivatedDef::Equip { cost }),
                        Parsed::Enchant(e) => fd.enchant = Some(e),
                        Parsed::DeckBuilding | Parsed::NoOp => {}
                        Parsed::Approx(n) => st = LineStatus::Approximated(n),
                        Parsed::Spell(sp) => {
                            let cur = fd.spell.get_or_insert(crate::script::SpellDef {
                                targets: vec![],
                                effects: vec![],
                                modes: vec![],
                                choose: 0,
                            });
                            let off = cur.targets.len() as u8;
                            let mut effs = sp.effects;
                            crate::script::offset_targets(&mut effs, off);
                            cur.targets.extend(sp.targets);
                            cur.effects.extend(effs);
                        }
                        Parsed::Trigger(t) => {
                            if contains_may(&t.effects) {
                                st = LineStatus::Approximated(
                                    "optional ('you may') effects are always performed".into(),
                                );
                            }
                            fd.triggers.push(t)
                        }
                        Parsed::Ability(a) => fd.activated.push(ActivatedDef::Ability(a)),
                        Parsed::CostReduction(c) => fd.cost_reductions.push(c),
                        Parsed::Cda(sel) => fd.cda_count = Some(sel),
                        Parsed::SelfPumpPer(sel) => fd.pump_per = Some(sel),
                        Parsed::EtbCounters(n) => fd.etb_plus_counters += n,
                        Parsed::MustAttack => fd.must_attack = true,
                        Parsed::Flashback(c) => fd.flashback = Some(c),
                    }
                }
                st
            }
        };
        fd.lines.push(LineReport {
            text: line.to_string(),
            status,
        });
        i += 1;
    }
    // A CDA line fixes the "*" P/T note.
    if fd.cda_count.is_some() {
        if let Some(l) = fd.lines.iter_mut().find(|l| l.text.starts_with("P/T ")) {
            l.status = LineStatus::Implemented;
        }
        notes.retain(|n| !n.contains("characteristic-defining"));
    }
    // Auras without a parsed enchant restriction cannot be cast correctly.
    if fd.type_line.has_sub("Aura") && fd.enchant.is_none() {
        notes.push(format!(
            "{}: Aura with an unsupported 'Enchant' restriction; cannot be cast",
            f.name
        ));
    }
    fd
}

/// Compile a card into an engine definition.
pub fn compile(card: &Card) -> CardDef {
    compile_depth(card, 0)
}

pub(crate) fn compile_depth(card: &Card, depth: u32) -> CardDef {
    let mut notes = vec![];
    let mut faces = vec![];
    for i in 0..card.faces.len() {
        faces.push(compile_face(card, i, &mut notes));
    }
    let tier = tier_of(&faces, &mut notes, card, depth);
    CardDef {
        oracle_id: card.oracle_id.clone(),
        name: card.name.clone(),
        layout: card.layout.clone(),
        faces,
        color_identity: card.color_identity,
        tier,
        notes,
        tags: mtg_cards::tags::derive_tags(card)
            .into_iter()
            .map(String::from)
            .collect(),
        is_token: card.is_token,
        script: COMPILER_VERSION.into(),
    }
}

fn contains_may(effs: &[crate::script::Effect]) -> bool {
    effs.iter()
        .any(|e| matches!(e, crate::script::Effect::May { .. }))
}

/// Fidelity tier from line statuses, layout, card types, Auras and created tokens; adds notes.
pub(crate) fn tier_of(faces: &[FaceDef], notes: &mut Vec<String>, card: &Card, depth: u32) -> Tier {
    let mut tier = Tier::A;
    let mut unparsed = 0;
    let mut total = 0;
    for f in faces {
        for l in &f.lines {
            total += 1;
            match &l.status {
                LineStatus::Implemented => {}
                LineStatus::Approximated(n) => {
                    tier = tier.max(Tier::B);
                    notes.push(format!("{}: {}", f.name, n));
                }
                LineStatus::Unparsed => {
                    tier = tier.max(Tier::C);
                    unparsed += 1;
                }
            }
        }
    }
    let layout_note = match &card.layout {
        Layout::Split => Some("split card: only the left half can be cast"),
        Layout::Adventure => Some("adventure: only the main card can be cast"),
        Layout::Flip if !crate::kwext::faces_change_state(faces) => {
            Some("flip card: does not flip")
        }
        Layout::Transform if !crate::kwext::faces_change_state(faces) => {
            Some("transforming card: does not transform")
        }
        Layout::Meld => Some("meld card: does not meld"),
        Layout::Prototype => Some("prototype: only the full version can be cast"),
        Layout::Mutate => Some("mutate: cast only as a normal creature"),
        _ => None,
    };
    if let Some(n) = layout_note {
        notes.push(n.to_string());
        tier = tier.max(Tier::B);
    }
    if unparsed > 0 {
        notes.push(format!(
            "{unparsed} of {total} rules lines inert (not yet implemented)"
        ));
    }
    if card
        .faces
        .iter()
        .any(|f| f.type_line.types.contains(&CardType::Other))
    {
        tier = Tier::X;
        notes.push("card type not representable (e.g. Plane, Scheme, Dungeon, Conspiracy)".into());
    }
    if faces[0].type_line.has_sub("Aura") && faces[0].enchant.is_none() {
        tier = tier.max(Tier::C);
    }
    // A card is only as exact as the tokens it creates.
    if depth < 2 {
        let mut specs = vec![];
        for f in faces {
            specs.extend(crate::effects::token_specs_of_face(f));
        }
        for sp in specs {
            let td = crate::effects::compile_token_depth(&sp, depth + 1);
            if td.tier > Tier::A {
                tier = tier.max(td.tier);
                notes.push(format!(
                    "creates {} token whose rules are tier {:?}: {}",
                    sp.name,
                    td.tier,
                    td.notes.join("; ")
                ));
            }
        }
    }
    tier
}
