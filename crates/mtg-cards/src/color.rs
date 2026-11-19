//! Colors and color sets.
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Color {
    W,
    U,
    B,
    R,
    G,
}

impl Color {
    pub const ALL: [Color; 5] = [Color::W, Color::U, Color::B, Color::R, Color::G];
    pub fn bit(self) -> u8 {
        1 << (self as u8)
    }
    pub fn from_char(c: char) -> Option<Color> {
        match c.to_ascii_uppercase() {
            'W' => Some(Color::W),
            'U' => Some(Color::U),
            'B' => Some(Color::B),
            'R' => Some(Color::R),
            'G' => Some(Color::G),
            _ => None,
        }
    }
    pub fn letter(self) -> char {
        ['W', 'U', 'B', 'R', 'G'][self as usize]
    }
    /// Basic land type that produces this color.
    pub fn basic_land_type(self) -> &'static str {
        ["Plains", "Island", "Swamp", "Mountain", "Forest"][self as usize]
    }
}

/// A set of colors as a 5-bit bitset (W=1, U=2, B=4, R=8, G=16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct Colors(pub u8);

impl Colors {
    pub const NONE: Colors = Colors(0);
    pub const ALL: Colors = Colors(0b11111);
    pub fn single(c: Color) -> Colors {
        Colors(c.bit())
    }
    pub fn contains(self, c: Color) -> bool {
        self.0 & c.bit() != 0
    }
    pub fn insert(&mut self, c: Color) {
        self.0 |= c.bit();
    }
    pub fn union(self, o: Colors) -> Colors {
        Colors(self.0 | o.0)
    }
    pub fn intersect(self, o: Colors) -> Colors {
        Colors(self.0 & o.0)
    }
    pub fn is_subset_of(self, o: Colors) -> bool {
        self.0 & !o.0 == 0
    }
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub fn count(self) -> u32 {
        self.0.count_ones()
    }
    pub fn iter(self) -> impl Iterator<Item = Color> {
        Color::ALL.into_iter().filter(move |c| self.contains(*c))
    }
    pub fn from_letters<S: AsRef<str>>(items: &[S]) -> Colors {
        let mut c = Colors::NONE;
        for s in items {
            for ch in s.as_ref().chars() {
                if let Some(col) = Color::from_char(ch) {
                    c.insert(col);
                }
            }
        }
        c
    }
}

impl fmt::Display for Colors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return write!(f, "C");
        }
        for c in self.iter() {
            write!(f, "{}", c.letter())?;
        }
        Ok(())
    }
}

impl Serialize for Colors {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let v: String = self.iter().map(|c| c.letter()).collect();
        s.serialize_str(&v)
    }
}

impl<'de> Deserialize<'de> for Colors {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(Colors::from_letters(&[s]))
    }
}
