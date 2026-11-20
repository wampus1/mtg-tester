//! Mana cost symbols and parsing of Scryfall-style cost strings like `{2}{W/U}{B/P}`.
use crate::color::{Color, Colors};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ManaSymbol {
    /// `{N}` generic mana.
    Generic(u32),
    /// `{W}` etc.
    Colored(Color),
    /// `{C}` colorless-specific mana.
    Colorless,
    /// `{W/U}` two-color hybrid.
    Hybrid(Color, Color),
    /// `{2/W}` monocolored hybrid: one W or two generic.
    MonoHybrid(Color),
    /// `{W/P}` Phyrexian: W or 2 life.
    Phyrexian(Color),
    /// `{W/U/P}` hybrid Phyrexian.
    HybridPhyrexian(Color, Color),
    /// `{C/W}` colorless or colored hybrid (rare).
    ColorlessHybrid(Color),
    /// `{S}` snow mana.
    Snow,
    /// `{X}` (also Y, Z) variable.
    X,
}

impl ManaSymbol {
    /// Contribution to mana value with X = 0.
    pub fn mana_value(&self) -> u32 {
        match self {
            ManaSymbol::Generic(n) => *n,
            ManaSymbol::MonoHybrid(_) => 2,
            ManaSymbol::X => 0,
            _ => 1,
        }
    }
    pub fn colors(&self) -> Colors {
        match self {
            ManaSymbol::Colored(c)
            | ManaSymbol::MonoHybrid(c)
            | ManaSymbol::Phyrexian(c)
            | ManaSymbol::ColorlessHybrid(c) => Colors::single(*c),
            ManaSymbol::Hybrid(a, b) | ManaSymbol::HybridPhyrexian(a, b) => {
                Colors::single(*a).union(Colors::single(*b))
            }
            _ => Colors::NONE,
        }
    }
}

impl fmt::Display for ManaSymbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManaSymbol::Generic(n) => write!(f, "{{{n}}}"),
            ManaSymbol::Colored(c) => write!(f, "{{{}}}", c.letter()),
            ManaSymbol::Colorless => write!(f, "{{C}}"),
            ManaSymbol::Hybrid(a, b) => write!(f, "{{{}/{}}}", a.letter(), b.letter()),
            ManaSymbol::MonoHybrid(c) => write!(f, "{{2/{}}}", c.letter()),
            ManaSymbol::Phyrexian(c) => write!(f, "{{{}/P}}", c.letter()),
            ManaSymbol::HybridPhyrexian(a, b) => write!(f, "{{{}/{}/P}}", a.letter(), b.letter()),
            ManaSymbol::ColorlessHybrid(c) => write!(f, "{{C/{}}}", c.letter()),
            ManaSymbol::Snow => write!(f, "{{S}}"),
            ManaSymbol::X => write!(f, "{{X}}"),
        }
    }
}

/// A parsed mana cost. `None` cost (e.g. lands) is represented by `ManaCost::default()` with `exists = false`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ManaCost {
    pub symbols: Vec<ManaSymbol>,
    /// False for objects with no mana cost at all (lands, some back faces). Distinct from `{0}`.
    pub exists: bool,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ManaParseError {
    #[error("unbalanced braces in mana cost '{0}'")]
    Unbalanced(String),
    #[error("unknown mana symbol '{{{0}}}'")]
    Unknown(String),
}

impl ManaCost {
    pub fn none() -> ManaCost {
        ManaCost {
            symbols: vec![],
            exists: false,
        }
    }
    pub fn generic(n: u32) -> ManaCost {
        ManaCost {
            symbols: if n > 0 {
                vec![ManaSymbol::Generic(n)]
            } else {
                vec![]
            },
            exists: true,
        }
    }
    pub fn parse(s: &str) -> Result<ManaCost, ManaParseError> {
        let s = s.trim();
        if s.is_empty() {
            return Ok(ManaCost::none());
        }
        let mut symbols = Vec::new();
        let mut rest = s;
        while !rest.is_empty() {
            let rest_trim = rest.trim_start();
            if rest_trim.is_empty() {
                break;
            }
            if !rest_trim.starts_with('{') {
                return Err(ManaParseError::Unbalanced(s.to_string()));
            }
            let end = rest_trim
                .find('}')
                .ok_or_else(|| ManaParseError::Unbalanced(s.to_string()))?;
            let inner = &rest_trim[1..end];
            symbols.push(parse_symbol(inner)?);
            rest = &rest_trim[end + 1..];
        }
        Ok(ManaCost {
            symbols,
            exists: true,
        })
    }
    pub fn mana_value(&self) -> u32 {
        self.symbols.iter().map(|s| s.mana_value()).sum()
    }
    pub fn colors(&self) -> Colors {
        self.symbols
            .iter()
            .fold(Colors::NONE, |a, s| a.union(s.colors()))
    }
    pub fn x_count(&self) -> u32 {
        self.symbols
            .iter()
            .filter(|s| matches!(s, ManaSymbol::X))
            .count() as u32
    }
    /// Number of pips of a given color (hybrid counts for both).
    pub fn pips(&self, c: Color) -> u32 {
        self.symbols
            .iter()
            .filter(|s| s.colors().contains(c))
            .count() as u32
    }
    /// Replace X symbols by generic mana of value x each, and merge generic.
    pub fn with_x(&self, x: u32) -> ManaCost {
        let mut generic = 0;
        let mut out = Vec::new();
        for s in &self.symbols {
            match s {
                ManaSymbol::Generic(n) => generic += n,
                ManaSymbol::X => generic += x,
                other => out.push(*other),
            }
        }
        if generic > 0 {
            out.insert(0, ManaSymbol::Generic(generic));
        }
        ManaCost {
            symbols: out,
            exists: true,
        }
    }
    /// Add generic mana (e.g. commander tax).
    pub fn plus_generic(&self, n: u32) -> ManaCost {
        let mut c = self.clone();
        c.exists = true;
        if n == 0 {
            return c;
        }
        if let Some(ManaSymbol::Generic(g)) = c
            .symbols
            .iter_mut()
            .find(|s| matches!(s, ManaSymbol::Generic(_)))
        {
            *g += n;
        } else {
            c.symbols.insert(0, ManaSymbol::Generic(n));
        }
        c
    }
    /// This cost plus another (additional costs such as kicker).
    pub fn plus(&self, o: &ManaCost) -> ManaCost {
        let mut c = self.clone();
        c.exists = true;
        for s in &o.symbols {
            match s {
                ManaSymbol::Generic(n) => c = c.plus_generic(*n),
                other => c.symbols.push(other.clone()),
            }
        }
        c
    }
    /// Remove up to n generic mana (cost reduction; never reduces colored requirements).
    pub fn minus_generic(&self, n: u32) -> ManaCost {
        let mut c = self.clone();
        let mut left = n;
        for s in c.symbols.iter_mut() {
            if let ManaSymbol::Generic(g) = s {
                let take = (*g).min(left);
                *g -= take;
                left -= take;
            }
        }
        c.symbols.retain(|s| !matches!(s, ManaSymbol::Generic(0)));
        c
    }
}

fn parse_symbol(inner: &str) -> Result<ManaSymbol, ManaParseError> {
    let up = inner.to_ascii_uppercase();
    if let Ok(n) = up.parse::<u32>() {
        return Ok(ManaSymbol::Generic(n));
    }
    let parts: Vec<&str> = up.split('/').collect();
    let col = |p: &str| -> Option<Color> {
        if p.len() == 1 {
            Color::from_char(p.chars().next().unwrap())
        } else {
            None
        }
    };
    let unknown = || ManaParseError::Unknown(inner.to_string());
    match parts.as_slice() {
        ["C"] => Ok(ManaSymbol::Colorless),
        ["S"] => Ok(ManaSymbol::Snow),
        ["X"] | ["Y"] | ["Z"] => Ok(ManaSymbol::X),
        [c] => col(c).map(ManaSymbol::Colored).ok_or_else(unknown),
        ["2", c] => col(c).map(ManaSymbol::MonoHybrid).ok_or_else(unknown),
        ["C", c] => col(c).map(ManaSymbol::ColorlessHybrid).ok_or_else(unknown),
        [c, "P"] => col(c).map(ManaSymbol::Phyrexian).ok_or_else(unknown),
        [a, b] => match (col(a), col(b)) {
            (Some(a), Some(b)) => Ok(ManaSymbol::Hybrid(a, b)),
            _ => Err(unknown()),
        },
        [a, b, "P"] => match (col(a), col(b)) {
            (Some(a), Some(b)) => Ok(ManaSymbol::HybridPhyrexian(a, b)),
            _ => Err(unknown()),
        },
        _ => Err(unknown()),
    }
}

impl fmt::Display for ManaCost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.exists {
            return Ok(());
        }
        if self.symbols.is_empty() {
            return write!(f, "{{0}}");
        }
        for s in &self.symbols {
            write!(f, "{s}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_basic() {
        let c = ManaCost::parse("{2}{W}{U}").unwrap();
        assert_eq!(c.mana_value(), 4);
        assert_eq!(c.to_string(), "{2}{W}{U}");
        assert_eq!(c.colors().to_string(), "WU");
    }
    #[test]
    fn parse_exotic() {
        let c = ManaCost::parse("{X}{2/W}{G/P}{W/U}{B/G/P}{C}{S}").unwrap();
        assert_eq!(c.mana_value(), 2 + 1 + 1 + 1 + 1 + 1);
        assert_eq!(c.x_count(), 1);
        assert_eq!(c.to_string(), "{X}{2/W}{G/P}{W/U}{B/G/P}{C}{S}");
        assert_eq!(c.with_x(3).mana_value(), 10);
    }
    #[test]
    fn empty_vs_zero() {
        assert!(!ManaCost::parse("").unwrap().exists);
        let z = ManaCost::parse("{0}").unwrap();
        assert!(z.exists);
        assert_eq!(z.mana_value(), 0);
    }
    #[test]
    fn bad() {
        assert!(ManaCost::parse("{Q}").is_err());
        assert!(ManaCost::parse("{2").is_err());
    }
    #[test]
    fn tax() {
        let c = ManaCost::parse("{1}{G}").unwrap().plus_generic(4);
        assert_eq!(c.to_string(), "{5}{G}");
        assert_eq!(
            ManaCost::parse("{G}").unwrap().plus_generic(2).to_string(),
            "{2}{G}"
        );
        assert_eq!(
            ManaCost::parse("{3}{G}")
                .unwrap()
                .minus_generic(5)
                .to_string(),
            "{G}"
        );
    }
}
