//! Type line parsing: "Legendary Artifact Creature — Golem Construct".
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CardType {
    Artifact,
    Battle,
    Creature,
    Enchantment,
    Instant,
    Kindred,
    Land,
    Planeswalker,
    Sorcery,
    /// Non-traditional types (Plane, Scheme, Conspiracy, Dungeon, Vanguard...).
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Supertype {
    Basic,
    Legendary,
    Snow,
    World,
    Ongoing,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct TypeLine {
    pub supertypes: Vec<Supertype>,
    pub types: Vec<CardType>,
    pub subtypes: Vec<String>,
}

impl TypeLine {
    pub fn parse(s: &str) -> TypeLine {
        let (left, right) = match s.split_once('—') {
            Some((l, r)) => (l, r),
            None => match s.split_once(" - ") {
                Some((l, r)) => (l, r),
                None => (s, ""),
            },
        };
        let mut t = TypeLine::default();
        for w in left.split_whitespace() {
            match w {
                "Basic" => t.supertypes.push(Supertype::Basic),
                "Legendary" => t.supertypes.push(Supertype::Legendary),
                "Snow" => t.supertypes.push(Supertype::Snow),
                "World" => t.supertypes.push(Supertype::World),
                "Ongoing" => t.supertypes.push(Supertype::Ongoing),
                "Artifact" => t.types.push(CardType::Artifact),
                "Battle" => t.types.push(CardType::Battle),
                "Creature" => t.types.push(CardType::Creature),
                "Enchantment" => t.types.push(CardType::Enchantment),
                "Instant" => t.types.push(CardType::Instant),
                "Kindred" | "Tribal" => t.types.push(CardType::Kindred),
                "Land" => t.types.push(CardType::Land),
                "Planeswalker" => t.types.push(CardType::Planeswalker),
                "Sorcery" => t.types.push(CardType::Sorcery),
                // "Token" appears in token type lines; it is not a card type.
                "Token" => {}
                _ => t.types.push(CardType::Other),
            }
        }
        t.subtypes = right.split_whitespace().map(|x| x.to_string()).collect();
        t
    }
    pub fn has(&self, ct: CardType) -> bool {
        self.types.contains(&ct)
    }
    pub fn has_super(&self, st: Supertype) -> bool {
        self.supertypes.contains(&st)
    }
    pub fn has_sub(&self, sub: &str) -> bool {
        self.subtypes.iter().any(|s| s.eq_ignore_ascii_case(sub))
    }
    pub fn is_permanent(&self) -> bool {
        self.types.iter().any(|t| {
            matches!(
                t,
                CardType::Artifact
                    | CardType::Battle
                    | CardType::Creature
                    | CardType::Enchantment
                    | CardType::Land
                    | CardType::Planeswalker
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse() {
        let t = TypeLine::parse("Legendary Artifact Creature — Golem Construct");
        assert!(t.has_super(Supertype::Legendary));
        assert!(t.has(CardType::Artifact) && t.has(CardType::Creature));
        assert_eq!(t.subtypes, vec!["Golem", "Construct"]);
        assert!(t.is_permanent());
        let i = TypeLine::parse("Instant");
        assert!(!i.is_permanent());
        let b = TypeLine::parse("Basic Snow Land — Forest");
        assert!(
            b.has_super(Supertype::Basic) && b.has_super(Supertype::Snow) && b.has_sub("forest")
        );
    }
}
