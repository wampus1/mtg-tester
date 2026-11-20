//! In-memory card database with exact, face-name and fuzzy name resolution.
use crate::model::{Card, Snapshot};
use std::collections::HashMap;
use std::sync::Arc;
use unicode_normalization::UnicodeNormalization;

/// Normalize a card name for lookup: strip diacritics, lowercase, unify quotes and slashes,
/// drop punctuation, collapse whitespace.
pub fn normalize_name(s: &str) -> String {
    let s = s.replace("//", "/").replace(['’', '‘'], "'");
    let mut out = String::with_capacity(s.len());
    for ch in s.nfkd() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch == '/' {
            out.push_str(" / ");
        } else if ch.is_whitespace() || ch == '-' || ch == '_' {
            out.push(' ');
        } else if ch == 'æ' || ch == 'Æ' {
            out.push_str("ae");
        } else if ch.is_alphanumeric() && !ch.is_ascii() {
            // Non-ASCII letters that have no decomposition (æ, ø): keep lowercase form.
            for l in ch.to_lowercase() {
                out.push(l);
            }
        }
        // other punctuation (apostrophes, commas, combining marks) dropped
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, PartialEq)]
pub enum MatchKind {
    Exact,
    FaceName,
    Fuzzy {
        score: f64,
        alternatives: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Resolved {
    pub card: Arc<Card>,
    pub kind: MatchKind,
}

pub struct CardDb {
    pub snapshot_id: String,
    pub source_updated_at: String,
    cards: Vec<Arc<Card>>,
    tokens: Vec<Arc<Card>>,
    by_name: HashMap<String, usize>,
    by_face: HashMap<String, usize>,
    by_oracle: HashMap<String, usize>,
    token_by_name: HashMap<String, Vec<usize>>,
    rulings: HashMap<String, Vec<crate::model::Ruling>>,
}

impl CardDb {
    pub fn from_snapshot(snap: Snapshot) -> CardDb {
        let mut db = CardDb {
            snapshot_id: snap.snapshot_id.clone(),
            source_updated_at: snap.source_updated_at.clone(),
            cards: Vec::new(),
            tokens: Vec::new(),
            by_name: HashMap::new(),
            by_face: HashMap::new(),
            by_oracle: HashMap::new(),
            token_by_name: HashMap::new(),
            rulings: HashMap::new(),
        };
        for c in snap.cards {
            let i = db.cards.len();
            let full = normalize_name(&c.name);
            // Prefer the commander-legal printing when names collide (e.g. playtest variants).
            let replace = match db.by_name.get(&full) {
                None => true,
                Some(&j) => {
                    db.cards[j].commander_legality != crate::model::Legality::Legal
                        && c.commander_legality == crate::model::Legality::Legal
                }
            };
            if replace {
                db.by_name.insert(full, i);
            }
            for f in &c.faces {
                db.by_face.entry(normalize_name(&f.name)).or_insert(i);
            }
            db.by_oracle.insert(c.oracle_id.clone(), i);
            db.cards.push(Arc::new(c));
        }
        for t in snap.tokens {
            let i = db.tokens.len();
            db.token_by_name
                .entry(normalize_name(&t.name))
                .or_default()
                .push(i);
            db.tokens.push(Arc::new(t));
        }
        for r in snap.rulings {
            db.rulings.entry(r.oracle_id.clone()).or_default().push(r);
        }
        db
    }

    pub fn len(&self) -> usize {
        self.cards.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }
    pub fn cards(&self) -> &[Arc<Card>] {
        &self.cards
    }
    pub fn by_oracle_id(&self, id: &str) -> Option<Arc<Card>> {
        self.by_oracle.get(id).map(|&i| self.cards[i].clone())
    }
    pub fn rulings(&self, oracle_id: &str) -> &[crate::model::Ruling] {
        self.rulings
            .get(oracle_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
    pub fn tokens_named(&self, name: &str) -> Vec<Arc<Card>> {
        self.token_by_name
            .get(&normalize_name(name))
            .map(|v| v.iter().map(|&i| self.tokens[i].clone()).collect())
            .unwrap_or_default()
    }

    /// Exact lookup by full name or face name (no fuzzy).
    pub fn get(&self, name: &str) -> Option<Arc<Card>> {
        let n = normalize_name(name);
        self.by_name
            .get(&n)
            .or_else(|| self.by_face.get(&n))
            .map(|&i| self.cards[i].clone())
    }

    /// Resolve a user-entered name: exact, then face name, then front-half of "A / B", then fuzzy.
    pub fn resolve(&self, name: &str) -> Option<Resolved> {
        let n = normalize_name(name);
        if n.is_empty() {
            return None;
        }
        if let Some(&i) = self.by_name.get(&n) {
            return Some(Resolved {
                card: self.cards[i].clone(),
                kind: MatchKind::Exact,
            });
        }
        if let Some(&i) = self.by_face.get(&n) {
            return Some(Resolved {
                card: self.cards[i].clone(),
                kind: MatchKind::FaceName,
            });
        }
        if let Some((front, _)) = n.split_once(" / ") {
            if let Some(&i) = self.by_face.get(front.trim()) {
                return Some(Resolved {
                    card: self.cards[i].clone(),
                    kind: MatchKind::FaceName,
                });
            }
        }
        // Prefix: "Thrasios" -> "Thrasios, Triton Hero". Shortest match wins.
        if n.len() >= 4 {
            let pre = format!("{n} ");
            let mut hits: Vec<usize> = self
                .by_name
                .iter()
                .filter(|(k, _)| k.starts_with(&pre))
                .map(|(_, &i)| i)
                .collect();
            hits.sort_by(|&a, &b| {
                self.cards[a]
                    .name
                    .len()
                    .cmp(&self.cards[b].name.len())
                    .then(self.cards[a].name.cmp(&self.cards[b].name))
            });
            hits.dedup();
            if let Some(&i) = hits.first() {
                let alternatives = hits
                    .iter()
                    .skip(1)
                    .take(3)
                    .map(|&j| self.cards[j].name.clone())
                    .collect();
                return Some(Resolved {
                    card: self.cards[i].clone(),
                    kind: MatchKind::Fuzzy {
                        score: 1.0,
                        alternatives,
                    },
                });
            }
        }
        // Fuzzy: Jaro-Winkler over full names and face names. Linear scan (~35k names) is
        // fast enough for interactive import (a few ms per unresolved line).
        let mut scored: Vec<(f64, usize)> = Vec::new();
        for (k, &i) in self.by_name.iter().chain(self.by_face.iter()) {
            let sc = strsim::jaro_winkler(&n, k);
            if sc > 0.88 {
                scored.push((sc, i));
            }
        }
        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap()
                .then(self.cards[a.1].name.cmp(&self.cards[b.1].name))
        });
        scored.dedup_by_key(|x| x.1);
        let (best, i) = *scored.first()?;
        let alternatives = scored
            .iter()
            .skip(1)
            .take(3)
            .map(|(_, j)| self.cards[*j].name.clone())
            .collect();
        Some(Resolved {
            card: self.cards[i].clone(),
            kind: MatchKind::Fuzzy {
                score: best,
                alternatives,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalize() {
        assert_eq!(normalize_name("Lim-Dûl's Vault"), "lim duls vault");
        assert_eq!(normalize_name("Fire // Ice"), "fire / ice");
        assert_eq!(normalize_name("Fire/Ice"), "fire / ice");
        assert_eq!(normalize_name("  Sol   Ring "), "sol ring");
        assert_eq!(normalize_name("Æther Vial"), "aether vial");
    }
}
