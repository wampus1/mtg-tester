//! Commander deck validation. Produces warnings by default; strict mode turns them into errors.
use crate::color::Colors;
use crate::db::CardDb;
use crate::deck::Deck;
use crate::model::{Card, Legality};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationReport {
    pub legal: bool,
    pub card_count: u32,
    pub color_identity: Colors,
    pub game_changers: Vec<String>,
    /// Lowest Commander Bracket allowed by the Game Changer count alone (1-2: none, 3: up to 3, 4: any).
    pub min_bracket_by_game_changers: u8,
    pub issues: Vec<Issue>,
}

impl ValidationReport {
    pub fn to_text(&self) -> String {
        let mut s = format!(
            "{} cards, color identity {}, {} Game Changer(s){}; lowest bracket by Game Changers: {}\nResult: {}\n",
            self.card_count,
            self.color_identity,
            self.game_changers.len(),
            if self.game_changers.is_empty() { String::new() } else { format!(" ({})", self.game_changers.join(", ")) },
            self.min_bracket_by_game_changers,
            if self.legal { "legal" } else { "not legal (see issues)" }
        );
        for i in &self.issues {
            s.push_str(
                &format!("{:?}: [{}] {}\n", i.severity, i.code, i.message)
                    .to_lowercase()
                    .replacen(&i.message.to_lowercase(), &i.message, 1),
            );
        }
        s
    }
}

fn pair_ok(a: &Card, b: &Card) -> Result<(), String> {
    let (fa, fb) = (&a.commander, &b.commander);
    if fa.partner && fb.partner {
        return Ok(());
    }
    if let (Some(x), Some(y)) = (&fa.partner_with, &fb.partner_with) {
        if x == &b.name && y == &a.name {
            return Ok(());
        }
    }
    if let (Some(x), Some(y)) = (&fa.partner_group, &fb.partner_group) {
        if x == y {
            return Ok(());
        }
    }
    if fa.friends_forever && fb.friends_forever {
        return Ok(());
    }
    if (fa.doctors_companion && fb.is_doctor) || (fb.doctors_companion && fa.is_doctor) {
        return Ok(());
    }
    if (fa.choose_a_background && fb.is_background) || (fb.choose_a_background && fa.is_background)
    {
        return Ok(());
    }
    Err(format!("'{}' and '{}' cannot be commanders together (no matching partner, background or companion ability)", a.name, b.name))
}

pub fn validate(db: &CardDb, deck: &Deck) -> ValidationReport {
    let mut issues = vec![];
    let mut push = |sev, code: &str, msg: String, card: Option<&str>| {
        issues.push(Issue {
            severity: sev,
            code: code.into(),
            message: msg,
            card: card.map(String::from),
        })
    };
    let get = |oid: &str| db.by_oracle_id(oid);
    let commanders: Vec<Arc<Card>> = deck
        .commanders
        .iter()
        .filter_map(|e| get(&e.oracle_id))
        .collect();
    let mut ci = Colors::NONE;
    for c in &commanders {
        ci = ci.union(c.color_identity);
    }
    match commanders.len() {
        0 => push(
            Severity::Error,
            "no_commander",
            "No commander selected".into(),
            None,
        ),
        1 => {
            let c = &commanders[0];
            if !c.commander.can_be_commander {
                push(Severity::Error, "not_commander", format!("'{}' cannot be a commander (not a legendary creature and no 'can be your commander' text)", c.name), Some(&c.name));
            }
        }
        2 => {
            for c in &commanders {
                if !c.commander.can_be_commander && !c.commander.is_background {
                    push(
                        Severity::Error,
                        "not_commander",
                        format!("'{}' cannot be a commander", c.name),
                        Some(&c.name),
                    );
                }
            }
            if let Err(m) = pair_ok(&commanders[0], &commanders[1]) {
                push(Severity::Error, "bad_pair", m, None);
            }
        }
        n => push(
            Severity::Error,
            "too_many_commanders",
            format!("{n} commanders listed; at most 2 are allowed"),
            None,
        ),
    }
    let count = deck.total_count();
    if count != 100 {
        push(
            Severity::Error,
            "card_count",
            format!("Deck has {count} cards including commanders; Commander requires exactly 100"),
            None,
        );
    }
    let mut gcs = vec![];
    let mut all: Vec<(Arc<Card>, u32)> = commanders.iter().map(|c| (c.clone(), 1)).collect();
    all.extend(
        deck.mainboard
            .iter()
            .filter_map(|e| get(&e.oracle_id).map(|c| (c, e.qty))),
    );
    for (c, qty) in &all {
        if c.game_changer && !gcs.contains(&c.name) {
            gcs.push(c.name.clone());
        }
        match c.commander_legality {
            Legality::Banned => push(
                Severity::Error,
                "banned",
                format!("'{}' is banned in Commander", c.name),
                Some(&c.name),
            ),
            Legality::NotLegal => push(
                Severity::Warning,
                "not_legal",
                format!(
                    "'{}' is not legal in Commander (e.g. Un-set, digital-only or playtest card)",
                    c.name
                ),
                Some(&c.name),
            ),
            _ => {}
        }
        if !c.color_identity.is_subset_of(ci) && !commanders.is_empty() {
            push(
                Severity::Error,
                "color_identity",
                format!(
                    "'{}' has color identity {} outside the commander identity {}",
                    c.name, c.color_identity, ci
                ),
                Some(&c.name),
            );
        }
        if *qty > 1 && !c.is_basic_land() && !c.commander.any_number_of_copies {
            match c.commander.max_copies {
                Some(m) if *qty <= m => {}
                _ => push(
                    Severity::Error,
                    "singleton",
                    format!("{} copies of '{}'; Commander allows one", qty, c.name),
                    Some(&c.name),
                ),
            }
        }
    }
    // Duplicates across commander and main.
    for c in &commanders {
        if deck.mainboard.iter().any(|e| e.oracle_id == c.oracle_id) {
            push(
                Severity::Error,
                "commander_in_deck",
                format!("Commander '{}' is also listed in the main deck", c.name),
                Some(&c.name),
            );
        }
    }
    if let Some(comp) = &deck.companion {
        if let Some(c) = get(&comp.oracle_id) {
            if !c.commander.companion {
                push(
                    Severity::Error,
                    "not_companion",
                    format!(
                        "'{}' is listed as companion but has no Companion ability",
                        c.name
                    ),
                    Some(&c.name),
                );
            } else {
                push(
                    Severity::Info,
                    "companion_unchecked",
                    format!(
                        "Companion '{}': its deckbuilding condition is not checked automatically",
                        c.name
                    ),
                    Some(&c.name),
                );
            }
            if !c.color_identity.is_subset_of(ci) {
                push(
                    Severity::Error,
                    "color_identity",
                    format!(
                        "Companion '{}' is outside the commander color identity",
                        c.name
                    ),
                    Some(&c.name),
                );
            }
        }
    }
    for u in &deck.unresolved {
        push(
            Severity::Error,
            "unresolved",
            format!(
                "Line {}: '{}' could not be matched to a card",
                u.line_no, u.raw_name
            ),
            Some(&u.raw_name),
        );
    }
    let min_bracket = match gcs.len() {
        0 => 1,
        1..=3 => 3,
        _ => 4,
    };
    let legal = !issues.iter().any(|i| i.severity == Severity::Error);
    ValidationReport {
        legal,
        card_count: count,
        color_identity: ci,
        game_changers: gcs,
        min_bracket_by_game_changers: min_bracket,
        issues,
    }
}
