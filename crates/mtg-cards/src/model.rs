//! Canonical card model. Every field here comes from card data; the engine and pilot read it
//! but never special-case card names.
use crate::color::Colors;
use crate::mana_cost::ManaCost;
use crate::typeline::{CardType, Supertype, TypeLine};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    Normal,
    Split,
    Flip,
    Transform,
    ModalDfc,
    Meld,
    Leveler,
    Class,
    Case,
    Saga,
    Adventure,
    Mutate,
    Prototype,
    Battle,
    Token,
    DoubleFacedToken,
    Emblem,
    Other(String),
}

impl Layout {
    pub fn from_scryfall(s: &str) -> Layout {
        match s {
            "normal" => Layout::Normal,
            "split" => Layout::Split,
            "flip" => Layout::Flip,
            "transform" => Layout::Transform,
            "modal_dfc" => Layout::ModalDfc,
            "meld" => Layout::Meld,
            "leveler" => Layout::Leveler,
            "class" => Layout::Class,
            "case" => Layout::Case,
            "saga" => Layout::Saga,
            "adventure" => Layout::Adventure,
            "mutate" => Layout::Mutate,
            "prototype" => Layout::Prototype,
            "battle" => Layout::Battle,
            "token" => Layout::Token,
            "double_faced_token" => Layout::DoubleFacedToken,
            "emblem" => Layout::Emblem,
            other => Layout::Other(other.to_string()),
        }
    }
    /// Layouts whose second face can be cast/played from hand directly.
    pub fn back_face_castable(&self) -> bool {
        matches!(self, Layout::ModalDfc | Layout::Split | Layout::Adventure)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Face {
    pub name: String,
    pub mana_cost: ManaCost,
    pub type_line_raw: String,
    pub type_line: TypeLine,
    pub oracle_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toughness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loyalty: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defense: Option<String>,
    pub colors: Colors,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Legality {
    Legal,
    NotLegal,
    Banned,
    Restricted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CommanderFlags {
    /// Legendary creature, or text says it can be your commander.
    pub can_be_commander: bool,
    /// Generic "Partner" keyword.
    pub partner: bool,
    /// "Partner with <name>".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner_with: Option<String>,
    /// "Partner—<group>" (partners only with cards of the same group).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner_group: Option<String>,
    pub friends_forever: bool,
    pub doctors_companion: bool,
    /// Is a Time Lord Doctor (pairs with Doctor's companion).
    pub is_doctor: bool,
    pub choose_a_background: bool,
    pub is_background: bool,
    pub companion: bool,
    /// Text allowing any number of copies ("A deck can have any number of cards named ...").
    pub any_number_of_copies: bool,
    /// Text allowing up to N copies (Seven Dwarves, Nazgûl).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_copies: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelatedPart {
    pub name: String,
    pub component: String,
    pub scryfall_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub oracle_id: String,
    pub name: String,
    pub layout: Layout,
    pub faces: Vec<Face>,
    pub mana_value: f32,
    pub colors: Colors,
    pub color_identity: Colors,
    pub keywords: Vec<String>,
    /// Mana symbols the card can produce, per Scryfall (`W`,`U`,`B`,`R`,`G`,`C`).
    pub produced_mana: Vec<String>,
    pub commander_legality: Legality,
    pub game_changer: bool,
    pub commander: CommanderFlags,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edhrec_rank: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<RelatedPart>,
    /// Printing used for display: set code and collector number.
    pub set: String,
    pub collector_number: String,
    #[serde(default)]
    pub is_token: bool,
}

impl Card {
    pub fn front(&self) -> &Face {
        &self.faces[0]
    }
    pub fn type_line(&self) -> &TypeLine {
        &self.faces[0].type_line
    }
    pub fn is_type(&self, t: CardType) -> bool {
        self.faces[0].type_line.has(t)
    }
    pub fn is_land(&self) -> bool {
        self.is_type(CardType::Land)
    }
    pub fn is_basic_land(&self) -> bool {
        let tl = self.type_line();
        tl.has_super(Supertype::Basic) && tl.has(CardType::Land)
    }
    /// Full oracle text of all faces joined.
    pub fn all_text(&self) -> String {
        self.faces
            .iter()
            .map(|f| f.oracle_text.as_str())
            .collect::<Vec<_>>()
            .join("\n//\n")
    }
    pub fn has_keyword(&self, kw: &str) -> bool {
        self.keywords.iter().any(|k| k.eq_ignore_ascii_case(kw))
    }
}

/// A versioned, immutable set of cards (the "card data snapshot").
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub schema_version: u32,
    /// sha256 (hex, first 16 chars) of the canonical card list JSON.
    pub snapshot_id: String,
    pub source: String,
    pub source_updated_at: String,
    pub created_at: String,
    pub cards: Vec<Card>,
    pub tokens: Vec<Card>,
    #[serde(default)]
    pub rulings: Vec<Ruling>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ruling {
    pub oracle_id: String,
    pub published_at: String,
    pub source: String,
    pub comment: String,
}

pub const SNAPSHOT_SCHEMA_VERSION: u32 = 1;
