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
}

impl Keyword {
    pub const ALL: [Keyword; 20] = [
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
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct KeywordSet(pub u32);
impl KeywordSet {
    pub fn has(self, k: Keyword) -> bool {
        self.0 & (1 << k as u32) != 0
    }
    pub fn insert(&mut self, k: Keyword) {
        self.0 |= 1 << k as u32;
    }
    pub fn union(self, o: KeywordSet) -> KeywordSet {
        KeywordSet(self.0 | o.0)
    }
    pub fn iter(self) -> impl Iterator<Item = Keyword> {
        Keyword::ALL.into_iter().filter(move |k| self.has(*k))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManaAbilityDef {
    pub tap: bool,
    pub life: u32,
    pub prod: ManaProd,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Filter {
    pub types: Vec<CardType>,
    pub subtypes: Vec<String>,
    /// Must be controlled by the source's controller.
    pub you_control: bool,
    /// Excludes the source itself.
    pub other: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StaticDef {
    /// Bonus to the object this permanent is attached to (Equipment, Auras).
    Attached { power: i32, toughness: i32, keywords: KeywordSet },
    /// Bonus to every permanent matching a filter.
    Anthem { filter: Filter, power: i32, toughness: i32, keywords: KeywordSet },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ActivatedDef {
    /// Attach to target creature you control; sorcery speed.
    Equip { cost: ManaCost },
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

pub const COMPILER_VERSION: &str = "parser-v0";

static REMINDER: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s*\([^)]*\)").unwrap());
static SELF_REF: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\bthis (creature|artifact|land|enchantment|equipment|aura|permanent|vehicle|planeswalker|card|spell)\b").unwrap());
static MANA_LINE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^\{T\}(?:, pay (\d+) life)?: add (.+?)\.(\s*~ deals 1 damage to you\.)?$").unwrap());
static SYM: Lazy<Regex> = Lazy::new(|| Regex::new(r"\{([WUBRGC])\}").unwrap());
static FIXED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(\{[WUBRGC]\})+$").unwrap());
static ONE_OF: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(\{[WUBRGC]\})(?:, (\{[WUBRGC]\}))*,? or (\{[WUBRGC]\})$").unwrap());
static ETB_TAPPED: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^~ enters( the battlefield)? tapped\.$").unwrap());
static ETB_TAPPED_UNLESS: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^~ enters( the battlefield)? tapped unless .*\.$|^as ~ enters, you may pay \d+ life\. if you don't, it enters tapped\.$").unwrap());
static DOESNT_UNTAP: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^~ doesn't untap during your untap step\.$").unwrap());
static ATTACHED_PT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^(equipped|enchanted) creature gets ([+-]\d+)/([+-]\d+)(?: and has (.+))?\.$").unwrap());
static ATTACHED_KW: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^(equipped|enchanted) creature has (.+)\.$").unwrap());
static ANTHEM: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^(other )?((?:[a-z]+ )*?)creatures you control get ([+-]\d+)/([+-]\d+)(?: and have (.+))?\.$").unwrap());
static ANTHEM_KW: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^(other )?((?:[a-z]+ )*?)creatures you control have (.+)\.$").unwrap());
static EQUIP: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^equip (\{[^}]+\})+$").unwrap());
static ENCHANT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^enchant (creature|land|artifact|enchantment|permanent|planeswalker|creature you control|land you control|artifact or creature)$").unwrap());
static DECKBUILD_KW: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^(partner( with .+)?|partner—.+|friends forever|choose a background|doctor's companion)$").unwrap());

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
        let v = SYM.captures_iter(b).map(|c| ManaType::from_letter(&c[1]).unwrap()).collect();
        return Some((ManaProd::Fixed(v), None));
    }
    if ONE_OF.is_match(b) {
        let v: Vec<ManaType> = SYM.captures_iter(b).map(|c| ManaType::from_letter(&c[1]).unwrap()).collect();
        return Some((ManaProd::OneOf(ManaTypeSet::of(&v)), None));
    }
    if lower == "one mana of any color" {
        return Some((ManaProd::OneOf(ManaTypeSet::of(&ManaType::COLORS)), None));
    }
    if lower == "one mana of any color in your commander's color identity" {
        return Some((ManaProd::CommanderIdentity, None));
    }
    if lower == "one mana of any type that a land an opponent controls could produce" || lower == "one mana of any color that a land an opponent controls could produce" {
        return Some((ManaProd::OneOf(ManaTypeSet::of(&ManaType::COLORS)), Some("assumes opponents' lands can produce every color".into())));
    }
    static ONE_COLOR: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(two|three|four|five) mana of any one color$").unwrap());
    static COMBO: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(two|three|four|five) mana in any combination of colors$").unwrap());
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
    let mut f = Filter { you_control: true, other, ..Default::default() };
    f.types.push(CardType::Creature);
    for w in words.split_whitespace() {
        let wl = w.to_ascii_lowercase();
        match wl.as_str() {
            "artifact" => f.types.push(CardType::Artifact),
            "enchantment" => f.types.push(CardType::Enchantment),
            "legendary" | "nontoken" | "token" | "attacking" | "blocking" | "tapped" | "untapped" | "white" | "blue" | "black" | "red" | "green" | "colorless" | "multicolored" => return None,
            _ => {
                let mut c = w.chars();
                let cap: String = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
                f.subtypes.push(cap);
            }
        }
    }
    Some(f)
}

enum Parsed {
    Keywords(KeywordSet),
    Mana(ManaAbilityDef, Option<String>),
    EntersTapped(Option<String>),
    Static(StaticDef),
    Activated(ActivatedDef),
    Enchant(Filter),
    DeckBuilding,
    Approx(String),
}

fn parse_line(line: &str) -> Option<Vec<Parsed>> {
    let l = line.trim();
    if let Some(c) = MANA_LINE.captures(l) {
        let life: u32 = c.get(1).map(|m| m.as_str().parse().unwrap_or(0)).unwrap_or(0);
        let (prod, mut note) = parse_mana_body(&c[2])?;
        let pain = c.get(3).is_some();
        if pain && note.is_none() {
            note = Some("1 damage to you modeled as paying 1 life".into());
        }
        return Some(vec![Parsed::Mana(ManaAbilityDef { tap: true, life: life + pain as u32, prod }, note)]);
    }
    if ETB_TAPPED.is_match(l) {
        return Some(vec![Parsed::EntersTapped(None)]);
    }
    if ETB_TAPPED_UNLESS.is_match(l) {
        return Some(vec![Parsed::EntersTapped(Some("conditional 'enters tapped': always enters tapped".into()))]);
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
        return Some(vec![Parsed::Static(StaticDef::Attached { power: c[2].parse().ok()?, toughness: c[3].parse().ok()?, keywords: kw })]);
    }
    if let Some(c) = ATTACHED_KW.captures(l) {
        let kw = parse_keyword_list(&c[2])?;
        return Some(vec![Parsed::Static(StaticDef::Attached { power: 0, toughness: 0, keywords: kw })]);
    }
    if let Some(c) = ANTHEM.captures(l) {
        let filter = parse_filter(c.get(2).map(|m| m.as_str()).unwrap_or(""), c.get(1).is_some())?;
        let kw = match c.get(5) {
            Some(m) => parse_keyword_list(m.as_str())?,
            None => KeywordSet::default(),
        };
        return Some(vec![Parsed::Static(StaticDef::Anthem { filter, power: c[3].parse().ok()?, toughness: c[4].parse().ok()?, keywords: kw })]);
    }
    if let Some(c) = ANTHEM_KW.captures(l) {
        let filter = parse_filter(c.get(2).map(|m| m.as_str()).unwrap_or(""), c.get(1).is_some())?;
        let kw = parse_keyword_list(&c[3])?;
        return Some(vec![Parsed::Static(StaticDef::Anthem { filter, power: 0, toughness: 0, keywords: kw })]);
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
            out.push(Parsed::Activated(ActivatedDef::Equip { cost }));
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
        lines: vec![],
    };
    let (p, pok) = parse_pt(&f.power);
    let (t, tok) = parse_pt(&f.toughness);
    fd.power = p;
    fd.toughness = t;
    if !(pok && tok) {
        notes.push(format!("{}: characteristic-defining power/toughness ({}/{}) not implemented; treated as 0", f.name, f.power.clone().unwrap_or_default(), f.toughness.clone().unwrap_or_default()));
        fd.lines.push(LineReport { text: format!("P/T {}/{}", f.power.clone().unwrap_or_default(), f.toughness.clone().unwrap_or_default()), status: LineStatus::Unparsed });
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
            let prod = if types.len() == 1 { ManaProd::Fixed(types) } else { ManaProd::OneOf(ManaTypeSet::of(&types)) };
            fd.mana_abilities.push(ManaAbilityDef { tap: true, life: 0, prod });
        }
    }
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let status = match parse_line(line) {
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
                        Parsed::Activated(a) => fd.activated.push(a),
                        Parsed::Enchant(e) => fd.enchant = Some(e),
                        Parsed::DeckBuilding => {}
                        Parsed::Approx(n) => st = LineStatus::Approximated(n),
                    }
                }
                st
            }
        };
        fd.lines.push(LineReport { text: line.to_string(), status });
    }
    // Auras without a parsed enchant restriction cannot be cast correctly.
    if fd.type_line.has_sub("Aura") && fd.enchant.is_none() {
        notes.push(format!("{}: Aura with an unsupported 'Enchant' restriction; cannot be cast", f.name));
    }
    fd
}

/// Compile a card into an engine definition.
pub fn compile(card: &Card) -> CardDef {
    let mut notes = vec![];
    let mut faces = vec![];
    for i in 0..card.faces.len() {
        faces.push(compile_face(card, i, &mut notes));
    }
    let mut tier = Tier::A;
    let mut unparsed = 0;
    let mut total = 0;
    for f in &faces {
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
        Layout::Flip => Some("flip card: does not flip"),
        Layout::Transform => Some("transforming card: does not transform"),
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
        notes.push(format!("{unparsed} of {total} rules lines inert (not yet implemented)"));
    }
    if card.faces.iter().any(|f| f.type_line.types.contains(&CardType::Other)) {
        tier = Tier::X;
        notes.push("card type not representable (e.g. Plane, Scheme, Dungeon, Conspiracy)".into());
    }
    if faces[0].type_line.has_sub("Aura") && faces[0].enchant.is_none() {
        tier = tier.max(Tier::C);
    }
    CardDef {
        oracle_id: card.oracle_id.clone(),
        name: card.name.clone(),
        layout: card.layout.clone(),
        faces,
        color_identity: card.color_identity,
        tier,
        notes,
        tags: mtg_cards::tags::derive_tags(card).into_iter().map(String::from).collect(),
        is_token: card.is_token,
        script: COMPILER_VERSION.into(),
    }
}
