//! Forge card-script translator (Forge is GPL-3.0; see NOTICE). Reads Forge `cardsfolder`
//! scripts and translates abilities into our DSL. Translation is whitelist-based: any Forge
//! parameter or API we do not understand leaves that ability inert (never guessed).
//!
//! The Scryfall card stays authoritative for names, costs, types and P/T; Forge supplies behavior.
use crate::behavior::*;
use crate::mana::{ManaType, ManaTypeSet};
use crate::script::*;
use crate::state::CounterKind;
use crate::Step;
use mtg_cards::{Card, CardType, ManaCost};
use std::collections::BTreeMap;

#[path = "forge_kw.rs"]
mod kw;

pub const FORGE_TRANSLATOR_VERSION: &str = "forge-v1";

thread_local! {
    /// First reason the current line failed to translate (diagnostics only).
    pub static FAIL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn fail(reason: impl Into<String>) {
    let reason = reason.into();
    if std::env::var_os("FAIL_BT").is_some() && reason.contains(&std::env::var("FAIL_BT").unwrap())
    {
        eprintln!(
            "FAIL {reason}\n{}",
            std::backtrace::Backtrace::force_capture()
        );
    }
    FAIL.with(|f| {
        let mut f = f.borrow_mut();
        if f.is_none() {
            *f = Some(reason.into());
        }
    });
}

thread_local! {
    /// An approximation note from the static line being translated.
    static STATIC_NOTE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn set_static_note(n: &str) {
    STATIC_NOTE.with(|s| *s.borrow_mut() = Some(n.to_string()));
}

thread_local! {
    /// Per-line failure reasons of the last `translate` call: (face, line index, reason).
    pub static LINE_REASONS: std::cell::RefCell<Vec<(usize, usize, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Take the recorded failure reason (and clear it).
pub fn take_fail() -> Option<String> {
    FAIL.with(|f| f.borrow_mut().take())
}

/// One face of a Forge script.
#[derive(Debug, Clone, Default)]
pub struct ForgeFace {
    pub name: String,
    pub lines: Vec<(String, String)>, // (key, value) for K/A/T/S/R
    pub svars: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default)]
pub struct ForgeCard {
    pub faces: Vec<ForgeFace>,
}

pub fn parse_script(text: &str) -> ForgeCard {
    let mut card = ForgeCard {
        faces: vec![ForgeFace::default()],
    };
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line == "ALTERNATE" {
            card.faces.push(ForgeFace::default());
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let f = card.faces.last_mut().unwrap();
        match k {
            "Name" => f.name = v.to_string(),
            "K" | "A" | "T" | "S" | "R" => f.lines.push((k.to_string(), v.to_string())),
            "SVar" => {
                if let Some((n, body)) = v.split_once(':') {
                    f.svars.insert(n.to_string(), body.to_string());
                }
            }
            _ => {}
        }
    }
    card
}

/// Parse "AB$ Draw | Cost$ T | NumCards$ 1" into (head api, params).
fn params(s: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for part in s.split(" | ") {
        if let Some((k, v)) = part.split_once("$ ").or_else(|| part.split_once('$')) {
            m.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    m
}

/// Parameters that never change game behavior.
const IGNORED: &[&str] = &[
    "SpellDescription",
    "StackDescription",
    "TriggerDescription",
    "Description",
    "AILogic",
    "AITgts",
    "TgtPrompt",
    "SelectPrompt",
    "PrecostDesc",
    "CostDesc",
    "IsCurse",
    "ChangeTypeDesc",
    "Reveal",
    "NoLooking",
    "AIPreference",
    "AITgtOwnCards",
    "AIManaPref",
    "ShowCurrentCard",
    "Secondary",
    "TriggerZones",
    "SpellDescriptionPrefix",
    "AITargetCheck",
    "AnnounceType",
    "ReplacementResult",
    "Mandatory",
    "ValidTgtsDesc",
    "ValidDescription",
    "NoResolvingCheck",
    "AINoRecursiveCheck",
    "AIHintCheck",
    "TgtPromptPlayer",
    "ChoiceTitle",
    "AILifeThreshold",
    "AIPhase",
    "AILogic2",
    "TokenDesc",
    "Image",
    "SpellDescriptionNoun",
    "Planeswalker",
    "Ultimate",
    "AmountDesc",
    "DamageDesc",
    "TokenOwner",
    "SVars",
    "PlayerTurnLimit",
];

struct Tx<'a> {
    face: &'a ForgeFace,
    targets: Vec<TargetSpec>,
    notes: Vec<String>,
    /// Number of targets of the API call being translated (multi-target spells).
    multi: usize,
    multi_min: usize,
    /// The number of targets is X: the j-th target's effects need X >= j+1.
    multi_x: bool,
    /// The last target declared before the API being translated (its parent's target).
    parent_target: Option<u8>,
    /// Name a die roll stores its result under ("ResultSVar$ Result").
    roll_svar: Option<String>,
    /// A translated construct is a declared approximation (line becomes tier B).
    approx: bool,
    /// The previous effect remembered the objects it moved ("Defined$ Remembered" refers to them).
    remembered: bool,
    /// Inside a "for each player" loop: "Remembered" players are the loop player.
    iter_player: bool,
    /// Translating a trigger about the card itself ("the triggered card" is the card).
    self_trigger: bool,
    /// The remembered objects are exactly the previous effect's target.
    remembered_target: bool,
    /// Translating an "attacker blocked by creature" trigger.
    block_trigger: bool,
    /// ... where this permanent is the blocker.
    blocker_self: bool,
    /// The previous effect looked at exactly the top card of your library (it is remembered).
    peeked_one: bool,
    /// Translating a "whenever a player casts" trigger ("the triggered spell" is the cast spell).
    cast_trigger: bool,
    /// Zone of the cards chosen by a ChooseCard earlier in this ability.
    chosen_zone: Option<String>,
}

fn known_or_fail(p: &BTreeMap<String, String>, allowed: &[&str]) -> Option<()> {
    for k in p.keys() {
        if !allowed.contains(&k.as_str())
            && !IGNORED.contains(&k.as_str())
            && k != "AB"
            && k != "SP"
            && k != "DB"
            && k != "SubAbility"
            && k != "Cost"
        {
            fail(format!("param {k}"));
            return None;
        }
    }
    Some(())
}

fn ctype(w: &str) -> Option<Option<CardType>> {
    Some(Some(match w {
        "Creature" => CardType::Creature,
        "Artifact" => CardType::Artifact,
        "Enchantment" => CardType::Enchantment,
        "Land" => CardType::Land,
        "Planeswalker" => CardType::Planeswalker,
        "Instant" => CardType::Instant,
        "Sorcery" => CardType::Sorcery,
        "Battle" => CardType::Battle,
        "Card" | "Permanent" => return Some(None),
        _ => return None,
    }))
}

/// Subtypes that exist in the card data (set once by the loader). A capitalized word in a Forge
/// expression counts as a subtype only if it is in this set; anything else is rejected.
pub static KNOWN_SUBTYPES: std::sync::OnceLock<std::collections::BTreeSet<String>> =
    std::sync::OnceLock::new();

fn is_subtype(w: &str) -> bool {
    KNOWN_SUBTYPES.get().map(|s| s.contains(w)).unwrap_or(false)
}

/// Forge "Valid" expression -> selector, e.g. "Creature.Artifact+Other+YouCtrl", "Artifact,Enchantment".
pub fn valid(expr: &str) -> Option<Selector> {
    let r = valid_inner(expr);
    if r.is_none() {
        let prop = expr
            .split(['.', '+', ','])
            .find(|p| {
                !p.is_empty()
                    && ctype(p).is_none()
                    && !is_subtype(p)
                    && ![
                        "YouCtrl",
                        "OppCtrl",
                        "Other",
                        "StrictlyOther",
                        "Basic",
                        "nonBasic",
                        "Snow",
                        "Historic",
                        "IsSaddled",
                        "IsMonstrous",
                        "EnchantedBy",
                        "EquippedBy",
                        "AttachedBy",
                        "token",
                        "nonToken",
                        "untapped",
                        "tapped",
                        "YouOwn",
                        "OppOwn",
                        "YouDontCtrl",
                        "IsCommander",
                        "Self",
                        "attacking",
                        "blocking",
                        "Legendary",
                        "nonLegendary",
                        "IsRemembered",
                        "ChosenType",
                        "ChosenColor",
                    ]
                    .contains(p)
                    && !p.starts_with("counters_")
                    && stat_prop(p).is_none()
                    && color_prop(p).is_none()
                    && !(p.starts_with("non") && ctype(&p[3..]).flatten().is_some())
            })
            .unwrap_or(expr);
        fail(format!("valid {prop}"));
    }
    r
}

fn valid_inner(expr: &str) -> Option<Selector> {
    // Alternatives with different properties ("Artifact.OppCtrl,Land.nonBasic+OppCtrl").
    let props: Vec<&str> = expr
        .split(',')
        .map(|a| a.split_once('.').map(|(_, p)| p).unwrap_or(""))
        .collect();
    if props.iter().any(|p| *p != props[0]) {
        let or: Option<Vec<Selector>> = expr.split(',').map(valid_inner).collect();
        return Some(Selector {
            or: or?,
            ..Default::default()
        });
    }
    let mut sel = Selector::default();
    let mut props_seen: Option<String> = None;
    for alt in expr.split(',') {
        let (head, props) = match alt.split_once('.') {
            Some((h, p)) => (h, p),
            None => (alt, ""),
        };
        if props_seen.as_deref().map(|p| p != props).unwrap_or(false) {
            return None; // different properties per alternative not representable
        }
        props_seen = Some(props.to_string());
        if head == "Snow" {
            sel.snow = true;
            continue;
        }
        if head == "Historic" {
            sel.historic = true;
            continue;
        }
        match ctype(head) {
            Some(Some(t)) => sel.any_type.push(t),
            Some(None) => {}
            None => {
                if is_subtype(head) {
                    sel.subtypes.push(head.to_string());
                } else {
                    return None;
                }
            }
        }
    }
    for p in props_seen
        .unwrap_or_default()
        .split('+')
        .filter(|p| !p.is_empty())
    {
        let p = match p.strip_prefix('!') {
            Some("token") => "nonToken",
            Some("Token") => "nonToken",
            Some("ChosenCard") => "nonChosenCard",
            Some(x) if ctype(x).flatten().is_some() => {
                sel.not_types.push(ctype(x).flatten().unwrap());
                continue;
            }
            Some(x) => {
                // Negated history/state properties.
                if !state_prop(x, false, &mut sel) {
                    return None;
                }
                continue;
            }
            None => p,
        };
        if state_prop(p, true, &mut sel) {
            continue;
        }
        match p {
            n if n.starts_with("named") && n.len() > 5 => {
                sel.name = Some(n[5..].replace(';', ","));
            }
            "YouCtrl" | "YouOwn" => sel.controller = Some(Who::You),
            "OppCtrl" | "OppOwn" | "YouDontCtrl" => sel.controller = Some(Who::Opponents),
            "IsCommander" => sel.commander = Some(true),
            "Other" | "StrictlyOther" => sel.other = true,
            "Basic" => sel.basic = true,
            "Snow" => sel.snow = true,
            "Historic" => sel.historic = true,
            "IsSaddled" => sel.saddled = Some(true),
            "IsMonstrous" => sel.monstrous = Some(true),
            "!IsMonstrous" | "notMonstrous" => sel.monstrous = Some(false),
            "EnchantedBy" | "EquippedBy" | "AttachedBy" => sel.attached_by_source = true,
            "nonBasic" => sel.nonbasic = true,
            "token" => sel.token = Some(true),
            "nonToken" => sel.token = Some(false),
            "untapped" => sel.tapped = Some(false),
            "tapped" => sel.tapped = Some(true),
            "attacking" => sel.attacking = Some(true),
            "ChosenType" => sel.chosen_type = true,
            "ChosenCard" | "ChosenCardStrict" => sel.chosen_card = Some(true),
            "nonChosenCard" => sel.chosen_card = Some(false),
            "IsRemembered" => sel.remembered = true,
            "ChosenColor" => sel.chosen_color = true,
            "Self" => sel.self_only = true,
            _ if p.starts_with("counters_") && counter_prop(p).is_some() => {
                sel.counters.push(counter_prop(p).unwrap())
            }
            "blocking" => sel.blocking = Some(true),
            "Legendary" => sel.legendary = Some(true),
            "nonLegendary" => sel.legendary = Some(false),
            "Colorless" => sel.colorless = Some(true),
            "nonColorless" => sel.colorless = Some(false),
            "MultiColor" | "Multicolor" => sel.multicolor = Some(true),
            "nonMultiColor" | "MonoColor" => sel.multicolor = Some(false),
            _ if p.ends_with("Source") && color_prop(&p[..p.len() - 6]).is_some() => {
                let (c, _) = color_prop(&p[..p.len() - 6]).unwrap();
                sel.colors_any |= c;
            }
            _ if color_prop(p).is_some() => {
                let (c, neg) = color_prop(p).unwrap();
                if neg {
                    sel.colors_none |= c;
                } else {
                    sel.colors_any |= c;
                }
            }
            _ if p.starts_with("with") && Keyword::parse(&kw_words(&p[4..])).is_some() => {
                sel.keywords
                    .push((Keyword::parse(&kw_words(&p[4..])).unwrap(), true));
            }
            _ if p.starts_with("without") && Keyword::parse(&kw_words(&p[7..])).is_some() => {
                sel.keywords
                    .push((Keyword::parse(&kw_words(&p[7..])).unwrap(), false));
            }
            _ if stat_prop(p).is_some() => sel.compare.push(stat_prop(p).unwrap()),
            _ => {
                if let Some(t) = p.strip_prefix("non").and_then(|x| ctype(x).flatten()) {
                    sel.not_types.push(t);
                } else if let Some(Some(t)) = ctype(p) {
                    sel.all_types.push(t);
                } else if is_subtype(p) {
                    sel.subtypes.push(p.to_string());
                } else {
                    return None;
                }
            }
        }
    }
    Some(sel)
}

/// Leave/dies triggers match the object after it moved: state and history properties
/// would need last known information.
fn lki_free(s: Selector) -> Option<Selector> {
    if s.uses_state() {
        fail("leaves/dies trigger on a state property (needs last known information)");
        return None;
    }
    Some(s)
}

/// Game-state and history properties ("kicked", "wasCastFromYourHand", "HasCounters",
/// "cmcLEX" with a computed X ...). `want` is false for a negated ("!") property.
fn state_prop(p: &str, want: bool, sel: &mut Selector) -> bool {
    let cast = |sel: &mut Selector, from: Option<&str>, by_you: bool| {
        sel.was_cast = Some(want);
        sel.cast_from = from.map(|s| s.to_string());
        if by_you && want && sel.controller.is_none() {
            sel.controller = Some(Who::You);
        }
    };
    match p {
        "kicked" => sel.kicked = Some(want),
        "notkicked" => sel.kicked = Some(!want),
        "wasCast" => cast(sel, None, false),
        "wasCastByYou" => cast(sel, None, true),
        "wasNotCast" => {
            sel.was_cast = Some(!want);
        }
        "wasCastFromHand" | "wasCastFromYourHand" => cast(sel, Some("hand"), false),
        "wasCastFromYourHandByYou" | "wasCastFromHandByYou" => cast(sel, Some("hand"), true),
        "wasCastFromGraveyard" | "wasCastFromYourGraveyard" => cast(sel, Some("graveyard"), false),
        "wasCastFromYourGraveyardByYou" | "wasCastFromGraveyardByYou" => {
            cast(sel, Some("graveyard"), true)
        }
        "wasCastFromExile" => cast(sel, Some("exile"), false),
        "ThisTurnEntered" => sel.entered_this_turn = Some(want),
        "HasCounters" => sel.has_counters = Some(want),
        "equipped" => sel.equipped = Some(want),
        "enchanted" => sel.enchanted = Some(want),
        "modified" => sel.modified = Some(want),
        "wasDealtDamageThisTurn" => sel.damaged = Some(want),
        "attackedThisCombat" => sel.attacked_this_combat = Some(want),
        "blockedThisCombat" => sel.blocked_this_combat = Some(want),
        "attacking" if !want => sel.attacking = Some(false),
        "blocking" if !want => sel.blocking = Some(false),
        "tapped" if !want => sel.tapped = Some(false),
        "untapped" if !want => sel.tapped = Some(true),
        _ if want && p.starts_with("non") && is_subtype(&p[3..]) && ctype(&p[3..]).is_none() => {
            sel.not_subtypes.push(p[3..].to_string())
        }
        _ if !want && is_subtype(p) && ctype(p).is_none() => sel.not_subtypes.push(p.to_string()),
        _ if want && stat_amount_prop(p).is_some() => {
            sel.compare_amount.push(stat_amount_prop(p).unwrap())
        }
        _ => return false,
    }
    true
}

/// "cmcLEX" / "powerGTY" where X is an SVar other than the paid X.
fn stat_amount_prop(p: &str) -> Option<(crate::script::StatKind, crate::script::Cmp, Amount)> {
    use crate::script::StatKind;
    let (stat, rest) = if let Some(r) = p.strip_prefix("power") {
        (StatKind::Power, r)
    } else if let Some(r) = p.strip_prefix("toughness") {
        (StatKind::Toughness, r)
    } else if let Some(r) = p.strip_prefix("cmc") {
        (StatKind::ManaValue, r)
    } else {
        return None;
    };
    if rest.len() < 3 || rest[2..].parse::<i32>().is_ok() {
        return None;
    }
    let cmp = crate::script::Cmp::parse(&rest[..2])?;
    let var = &rest[2..];
    let body = SVAR_CTX.with(|c| c.borrow().get(var).cloned())?;
    if body == "Count$xPaid" {
        return None;
    }
    let a = svar_amount(&body)?;
    Some((stat, cmp, a))
}

/// Forge color properties: "White", "nonBlack" -> (color bits, negated).
fn color_prop(p: &str) -> Option<(u8, bool)> {
    let (neg, name) = match p.strip_prefix("non") {
        Some(x) => (true, x),
        None => (false, p),
    };
    let c = match name {
        "White" => mtg_cards::Color::W,
        "Blue" => mtg_cards::Color::U,
        "Black" => mtg_cards::Color::B,
        "Red" => mtg_cards::Color::R,
        "Green" => mtg_cards::Color::G,
        _ => return None,
    };
    Some((c.bit(), neg))
}

/// "counters_GE7_QUEST" -> ("QUEST", GE, 7).
fn counter_prop(p: &str) -> Option<(String, crate::script::Cmp, i32)> {
    let rest = p.strip_prefix("counters_")?;
    let mut it = rest.splitn(2, '_');
    let cmpn = it.next()?;
    let kind = it.next()?;
    if cmpn.len() < 3 {
        return None;
    }
    Some((
        kind.to_string(),
        crate::script::Cmp::parse(&cmpn[..2])?,
        cmpn[2..].parse().ok()?,
    ))
}

/// "FirstStrike" -> "first strike".
fn kw_words(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch.is_uppercase() && i > 0 {
            out.push(' ');
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

/// "powerGE4", "toughnessLE2", "cmcLE3" -> numeric comparison.
fn stat_prop(p: &str) -> Option<(crate::script::StatKind, crate::script::Cmp, i32)> {
    use crate::script::StatKind;
    let (stat, rest) = if let Some(r) = p.strip_prefix("power") {
        (StatKind::Power, r)
    } else if let Some(r) = p.strip_prefix("toughness") {
        (StatKind::Toughness, r)
    } else if let Some(r) = p.strip_prefix("cmc") {
        (StatKind::ManaValue, r)
    } else {
        return None;
    };
    if rest.len() < 3 {
        return None;
    }
    let cmp = crate::script::Cmp::parse(&rest[..2])?;
    if &rest[2..] == "X"
        && SVAR_CTX.with(|c| {
            c.borrow()
                .get("X")
                .map(|x| x == "Count$xPaid")
                .unwrap_or(false)
        })
    {
        return Some((stat, cmp, crate::script::X_SENTINEL));
    }
    let n: i32 = rest[2..].parse().ok()?;
    Some((stat, cmp, n))
}

thread_local! {
    /// SVars of the face being translated (for amounts that refer to other SVars).
    static SVAR_CTX: std::cell::RefCell<BTreeMap<String, String>> = std::cell::RefCell::new(BTreeMap::new());
}

/// Forge's arithmetic suffix ("Count$Valid Creature/Plus.1"): the base expression and the
/// operator. `Err` for an operator we do not support.
fn split_math(sv: &str) -> Result<(&str, Option<(&'static str, i32)>), String> {
    let Some((base, ops)) = sv.split_once('/') else {
        return Ok((sv, None));
    };
    let ops = ops.split('/').next().unwrap_or("");
    let (name, num) = match ops.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (ops, None),
    };
    let n: Option<i32> = num.and_then(|x| x.parse().ok());
    if num.is_some() && n.is_none() {
        return Err(format!("amount math {name} by a variable"));
    }
    // Order matters: Forge tests with "contains", NMinus before Minus.
    let op: &'static str = match name {
        "Plus" => "plus",
        "NMinus" => "nminus",
        "Minus" => "minus",
        "Twice" | "Double" => return Ok((base, Some(("times", 2)))),
        "Thrice" => return Ok((base, Some(("times", 3)))),
        "HalfUp" => return Ok((base, Some(("halfup", 0)))),
        "HalfDown" => return Ok((base, Some(("halfdown", 0)))),
        "Negative" => return Ok((base, Some(("negative", 0)))),
        "Times" => "times",
        "LimitMax" => "limitmax",
        "LimitMin" => "limitmin",
        o => return Err(format!("amount math {o}")),
    };
    match n {
        Some(n) => Ok((base, Some((op, n)))),
        None => Err(format!("amount math {name} without a number")),
    }
}

/// Arithmetic by another SVar ("Count$Valid Creature/Plus.Y"): `None` if the operand is a
/// number (plain `split_math`), else the combined amount (or a failure).
fn var_math(sv: &str, resolve: &dyn Fn(&str) -> Option<Amount>) -> Option<Option<Amount>> {
    let (base, ops) = sv.split_once('/')?;
    let ops = ops.split('/').next().unwrap_or("");
    let (name, var) = ops.split_once('.')?;
    if var.parse::<i32>().is_ok() {
        return None;
    }
    let Some(body) = SVAR_CTX.with(|c| c.borrow().get(var).cloned()) else {
        fail(format!("amount math {name} by a variable"));
        return Some(None);
    };
    let (Some(a), Some(b)) = (resolve(base), resolve(&body)) else {
        return Some(None);
    };
    let neg = |x: Amount| Amount::Math {
        amount: Box::new(x),
        op: "negative".into(),
        n: 0,
    };
    Some(Some(match name {
        "Plus" => Amount::Sum(Box::new(a), Box::new(b)),
        "NMinus" => Amount::Sum(Box::new(b), Box::new(neg(a))),
        "Minus" => Amount::Sum(Box::new(a), Box::new(neg(b))),
        "Times" => Amount::Product(Box::new(a), Box::new(b)),
        _ => {
            fail(format!("amount math {name} by a variable"));
            return Some(None);
        }
    }))
}

/// Forge's "Count$Metalcraft.A.B"-style switches: (condition amount, threshold, A, B).
fn switch_amount(sv: &str) -> Option<Amount> {
    let rest = sv.strip_prefix("Count$")?;
    let mut it = rest.split('.');
    let key = it.next()?;
    let (a, b) = (it.next()?, it.next()?);
    let (yes, no): (i32, i32) = (a.parse().ok()?, b.parse().ok()?);
    let (amount, n) = match key {
        "Metalcraft" => (
            Amount::Count(Selector {
                any_type: vec![CardType::Artifact],
                controller: Some(Who::You),
                ..Default::default()
            }),
            3,
        ),
        "Delirium" => (Amount::GraveyardCardTypes, 4),
        "Threshold" => (
            Amount::CountZone {
                zone: "graveyard".into(),
                filter: Selector {
                    controller: Some(Who::You),
                    ..Default::default()
                },
            },
            7,
        ),
        "Hellbent" => {
            let hand = Amount::CountZone {
                zone: "hand".into(),
                filter: Selector {
                    controller: Some(Who::You),
                    ..Default::default()
                },
            };
            return Some(Amount::Compare {
                amount: Box::new(hand),
                cmp: crate::script::Cmp::EQ,
                n: 0,
                yes,
                no,
            });
        }
        "Morbid" => (
            Amount::EnteredThisTurn {
                to: "graveyard".into(),
                from: Some("battlefield".into()),
                filter: Selector {
                    any_type: vec![CardType::Creature],
                    ..Default::default()
                },
            },
            1,
        ),
        _ => return None,
    };
    Some(Amount::Compare {
        amount: Box::new(amount),
        cmp: crate::script::Cmp::GE,
        n,
        yes,
        no,
    })
}

/// "Count$ThisTurnEntered_Graveyard_from_Battlefield_Creature", "Count$ThisTurnCast_Card.YouCtrl".
fn entered_amount(sv: &str) -> Option<Amount> {
    let zone = |z: &str| -> Option<String> {
        Some(
            match z {
                "Battlefield" => "battlefield",
                "Graveyard" => "graveyard",
                "Exile" => "exile",
                "Hand" => "hand",
                _ => return None,
            }
            .to_string(),
        )
    };
    let (to, from, v) = if let Some(v) = sv.strip_prefix("Count$ThisTurnCast_") {
        ("stack".to_string(), None, v)
    } else {
        let r = sv.strip_prefix("Count$ThisTurnEntered_")?;
        let (to_s, rest) = r.split_once('_')?;
        match rest.strip_prefix("from_") {
            Some(r2) => {
                let (fr, v) = r2.split_once('_')?;
                (zone(to_s)?, Some(zone(fr)?), v)
            }
            None => (zone(to_s)?, None, rest),
        }
    };
    let filter = valid(v)?;
    // Only last-known types, controller and token status are recorded.
    let reduced = Selector {
        any_type: filter.any_type.clone(),
        all_types: filter.all_types.clone(),
        not_types: filter.not_types.clone(),
        subtypes: filter.subtypes.clone(),
        not_subtypes: filter.not_subtypes.clone(),
        controller: filter.controller.clone(),
        token: filter.token,
        ..Default::default()
    };
    if reduced != filter {
        fail("amount of cards entered this turn with a property");
        return None;
    }
    Some(Amount::EnteredThisTurn { to, from, filter })
}

fn with_math(a: Amount, m: Option<(&'static str, i32)>) -> Amount {
    match m {
        None => a,
        Some((op, n)) => Amount::Math {
            amount: Box::new(a),
            op: op.into(),
            n,
        },
    }
}

/// A Forge SVar count expression as an amount (no resolution context needed except X).
fn svar_amount(sv: &str) -> Option<Amount> {
    if !sv.starts_with("Count$Compare") {
        if let Some(r) = var_math(sv, &|x| svar_amount(x)) {
            return r;
        }
    }
    if let Some(a) = switch_amount(sv).or_else(|| {
        (sv.starts_with("Count$ThisTurnEntered_") || sv.starts_with("Count$ThisTurnCast_"))
            .then(|| entered_amount(sv))
            .flatten()
    }) {
        return Some(a);
    }
    if let Some(v) = sv.strip_prefix("SVar$") {
        let body = SVAR_CTX.with(|c| c.borrow().get(v).cloned())?;
        if body.starts_with("SVar$") {
            return None;
        }
        return svar_amount(&body);
    }
    match sv {
        "Count$TimesKicked" => return Some(Amount::TimesKicked),
        "Count$CastTotalManaSpent" => return Some(Amount::ManaSpent),
        "Count$Converge" => return Some(Amount::ColorsSpent),
        "PlayerCountOpponents$Amount" => return Some(Amount::Opponents),
        "PlayerCountOpponents$HighestCounters.Poison" => {
            return Some(Amount::OpponentsStat("poison".into()))
        }
        "PlayerCountOpponents$HighestCardsInGraveyard" => {
            return Some(Amount::OpponentsStat("graveyard".into()))
        }
        "PlayerCountOpponents$LowestLifeTotal" => {
            return Some(Amount::OpponentsStat("life".into()))
        }
        "Sacrificed$CardPower" => return Some(Amount::SacrificedPower),
        "Sacrificed$CardManaCost" => return Some(Amount::SacrificedManaValue),
        "Sacrificed$CardToughness" => return Some(Amount::SacrificedToughness),
        "Count$Domain" => return Some(Amount::Domain),
        "Count$YouDrewThisTurn" => return Some(Amount::DrawnThisTurn),
        "Count$LifeOppsLostThisTurn" => return Some(Amount::OpponentsLifeLostThisTurn),
        "Count$Party" => return Some(Amount::Party),
        "Count$CardsInYourHand" => {
            return Some(Amount::CountZone {
                zone: "hand".into(),
                filter: Selector {
                    controller: Some(Who::You),
                    ..Default::default()
                },
            })
        }
        _ => {}
    }
    if sv.contains('/') && !sv.starts_with("Count$Compare") {
        let (base, m) = match split_math(sv) {
            Ok(x) => x,
            Err(e) => {
                fail(e);
                return None;
            }
        };
        return Some(with_math(svar_amount(base)?, m));
    }
    if sv == "Count$xPaid" {
        return Some(Amount::X);
    }
    if sv == "TriggerCount$DamageAmount" || sv == "TriggerCount$LifeAmount" {
        return Some(Amount::EventAmount);
    }
    if sv == "Count$AttackersDeclared" {
        return Some(Amount::AttackersThisTurn);
    }
    if let Some(k) = sv.strip_prefix("Count$YourCounters") {
        return Some(Amount::YourCounters(k.to_ascii_uppercase()));
    }
    if let Some(v) = sv.strip_prefix("Count$Valid ") {
        return Some(Amount::Count(valid(v)?));
    }
    if let Some(v) = sv.strip_prefix("Count$ValidGraveyard ") {
        return Some(Amount::CountZone {
            zone: "graveyard".into(),
            filter: valid(v)?,
        });
    }
    if let Some(v) = sv.strip_prefix("Count$ValidLibrary ") {
        return Some(Amount::CountZone {
            zone: "library".into(),
            filter: valid(v)?,
        });
    }
    if let Some(v) = sv.strip_prefix("Count$ValidHand ") {
        return Some(Amount::CountZone {
            zone: "hand".into(),
            filter: valid(v)?,
        });
    }
    if let Some(k) = sv.strip_prefix("Count$CardCounters.") {
        return Some(Amount::CountersOnSelf(k.to_string()));
    }
    if let Some(c) = sv.strip_prefix("Count$Devotion.") {
        let mut bits = 0u8;
        for w in c.split(['.', ' ', ',']) {
            if let Some((b, _)) = color_prop(w) {
                bits |= b;
            }
        }
        return (bits != 0).then_some(Amount::Devotion(bits));
    }
    if let Some(r) = sv.strip_prefix("Count$Kicked.") {
        let mut it = r.split('.');
        let a: i32 = it.next()?.parse().ok()?;
        let b: i32 = it.next()?.parse().ok()?;
        return Some(Amount::IfKicked(a, b));
    }
    if sv.starts_with("Count$Compare ") {
        return compare_amount(sv, &|inner| svar_amount(inner));
    }
    match sv {
        "Count$LifeYouGainedThisTurn" => return Some(Amount::LifeGainedThisTurn),
        "Count$CardPower" => return Some(Amount::SourcePower),
        "Count$CardToughness" => return Some(Amount::SourceToughness),
        "Count$YourLifeTotal" => return Some(Amount::YourLife),
        _ => {}
    }
    if let Some(n) = sv.strip_prefix("Number$") {
        return n.parse().ok().map(Amount::N);
    }
    fail(format!(
        "amount {}",
        sv.split([' ', '/']).next().unwrap_or(sv)
    ));
    None
}

/// "Count$Compare Y GE1.A.B": A if the SVar Y compares true, else B.
fn compare_amount(sv: &str, inner_amount: &dyn Fn(&str) -> Option<Amount>) -> Option<Amount> {
    let r = sv.strip_prefix("Count$Compare ")?;
    let mut it = r.split_whitespace();
    let var = it.next()?;
    let rest = it.next()?;
    let mut parts = rest.split('.');
    let cmpn = parts.next()?;
    let (yes, no): (i32, i32) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let cmp = crate::script::Cmp::parse(cmpn.get(..2)?)?;
    let n: i32 = cmpn.get(2..)?.parse().ok()?;
    let inner = SVAR_CTX.with(|c| c.borrow().get(var).cloned())?;
    let a = inner_amount(&inner)?;
    Some(Amount::Compare {
        amount: Box::new(a),
        cmp,
        n,
        yes,
        no,
    })
}

fn mana_cost(s: &str) -> Option<ManaCost> {
    // Forge: "2 U U", "W/U", "2/W", "W/P", "X R"
    let mut out = String::new();
    for t in s.split_whitespace() {
        out.push_str(&format!("{{{t}}}"));
    }
    ManaCost::parse(&out).ok()
}

impl<'a> Tx<'a> {
    fn amount(&self, s: Option<&String>, default: i32) -> Option<Amount> {
        let Some(s) = s else {
            return Some(Amount::N(default));
        };
        if let Ok(n) = s.parse() {
            return Some(Amount::N(n));
        }
        if self.roll_svar.as_deref() == Some(s.as_str()) {
            return Some(Amount::RollResult);
        }
        let Some(sv) = self.face.svars.get(s.as_str()) else {
            fail(format!("amount {s}"));
            return None;
        };
        self.svar_value(sv)
    }

    /// An SVar's expression as an amount, with this ability's context (targets, remembered).
    fn svar_value(&self, sv: &str) -> Option<Amount> {
        if !sv.starts_with("Count$Compare") {
            if let Some(r) = var_math(sv, &|x| self.svar_value(x)) {
                return r;
            }
        }
        if sv.contains('/') && !sv.starts_with("Count$Compare") {
            let (base, m) = match split_math(sv) {
                Ok(x) => x,
                Err(e) => {
                    fail(e);
                    return None;
                }
            };
            return Some(with_math(self.svar_value(base)?, m));
        }
        if sv == "Count$xPaid" {
            return Some(Amount::X);
        }
        let last = self.targets.len().checked_sub(1).map(|x| x as u8);
        match sv {
            "Targeted$CardPower" | "TargetedLKI$CardPower" => return last.map(Amount::TargetPower),
            "TargetedPlayer$CardsInHand" => return last.map(Amount::TargetHandSize),
            "Targeted$CardToughness" | "TargetedLKI$CardToughness" => {
                return last.map(Amount::TargetToughness)
            }
            "TriggeredCard$CardToughness" | "TriggeredCardLKICopy$CardToughness"
                if self.self_trigger =>
            {
                return Some(Amount::SourceToughness)
            }
            "TriggeredCard$CardToughness" | "TriggeredCardLKICopy$CardToughness"
                if self.cast_trigger || self.block_trigger =>
            {
                return Some(Amount::EventObjectToughness)
            }
            // The parent ability's target ("target creature you control deals damage equal to
            // its power to ...").
            "ParentTargeted$CardPower" | "ParentTargetedLKI$CardPower" => {
                return self.parent_target.map(Amount::TargetPower)
            }
            "ParentTargeted$CardManaCost" => {
                return self.parent_target.map(Amount::TargetManaValue)
            }
            "TriggeredCard$CardPower" | "TriggeredCardLKICopy$CardPower" if self.self_trigger => {
                return Some(Amount::SourcePower)
            }
            "TriggeredCard$CardPower"
            | "TriggeredCardLKICopy$CardPower"
            | "TriggeredSpellAbility$CardPower"
                if self.cast_trigger || self.block_trigger =>
            {
                return Some(Amount::EventObjectPower)
            }
            "TriggeredCard$CastTotalManaSpent" | "TriggeredSpellAbility$CastTotalManaSpent"
                if self.cast_trigger =>
            {
                return Some(Amount::EventObjectManaSpent)
            }
            "TriggeredPlayer$CardsInHand" => return Some(Amount::EventPlayerHandSize),
            "TriggeredCard$CardManaCost"
            | "TriggeredCardLKICopy$CardManaCost"
            | "TriggeredCard$CardManaCostLKI"
            | "TriggeredSpellAbility$CardManaCost"
            | "TriggeredSpellAbility$CardManaCostLKI"
                if self.cast_trigger =>
            {
                return Some(Amount::EventObjectManaValue)
            }
            "Targeted$CardManaCost" | "TargetedLKI$CardManaCost" => {
                return last.map(Amount::TargetManaValue)
            }
            // The remembered card is the previous effect's target ("its mana value").
            "Remembered$CardManaCost" | "RememberedLKI$CardManaCost" if self.remembered_target => {
                return last.map(Amount::TargetManaValue)
            }
            "Remembered$CardPower" | "RememberedLKI$CardPower" if self.remembered_target => {
                return last.map(Amount::TargetPower)
            }
            "Remembered$Amount" if self.remembered => return Some(Amount::PreviousCount),
            v if self.remembered && v.starts_with("Remembered$Valid ") => {
                return Some(Amount::PreviousMatching(valid(
                    v.trim_start_matches("Remembered$Valid "),
                )?))
            }
            "Remembered$CardManaCost" | "RememberedLKI$CardManaCost" if self.remembered => {
                return Some(Amount::PreviousManaValue)
            }
            "Remembered$CardPower" | "RememberedLKI$CardPower" if self.remembered => {
                return Some(Amount::PreviousPower)
            }
            _ => {}
        }
        if sv.starts_with("Count$Compare ") {
            return compare_amount(sv, &|inner| self.svar_value(inner));
        }
        svar_amount(sv)
    }

    /// A resolution-time cost: mana (with X/Y computed amounts), PayLife<N>, Discard<N/valid>,
    /// Sac<N/valid>, DamageYou<N> (modeled as paying life).
    fn cost_x(&mut self, uc: &str) -> Option<crate::script::CostX> {
        let mut c = crate::script::CostX::default();
        let mut mana = vec![];
        let mut fixed_rule = false;
        for t in uc.split_whitespace() {
            let inner = |pre: &str| t.strip_prefix(pre).and_then(|x| x.strip_suffix('>'));
            if let Some(n) = inner("PayLife<") {
                c.life += n.parse::<u32>().ok().or_else(|| {
                    fail("UnlessCost (non-mana or variable)");
                    None
                })?;
            } else if let Some(n) = inner("DamageYou<") {
                c.life += n.parse::<u32>().ok()?;
                self.notes
                    .push("damage to you as a cost is modeled as paying life".into());
            } else if let Some(x) = inner("Discard<").or_else(|| inner("Sac<")) {
                let mut it = x.split('/');
                let Some(n) = it.next().and_then(|n| n.parse::<u32>().ok()) else {
                    fail("UnlessCost (non-mana or variable)");
                    return None;
                };
                let v = it.next().unwrap_or("Card");
                let sel = if v == "Hand" {
                    Selector::default()
                } else {
                    valid(v)?
                };
                if t.starts_with("Discard") {
                    if v == "Hand" {
                        fail("UnlessCost discard hand");
                        return None;
                    }
                    c.discard = Some((n, sel));
                } else {
                    c.sacrifice = Some((n, sel));
                }
                fixed_rule = true;
            } else if t
                .chars()
                .all(|ch| ch.is_ascii_digit() || "WUBRGC".contains(ch))
            {
                mana.push(t);
            } else if let Some(sv) = self.face.svars.get(t).cloned() {
                if c.generic.is_some() {
                    fail("UnlessCost (non-mana or variable)");
                    return None;
                }
                let _ = sv;
                c.generic = Some(self.amount(Some(&t.to_string()), 0)?);
            } else {
                fail("UnlessCost (non-mana or variable)");
                return None;
            }
        }
        if !mana.is_empty() {
            c.mana = Some(mana_cost(&mana.join(" "))?);
        }
        if fixed_rule {
            self.notes.push(
                "the card discarded or permanent sacrificed for the cost is chosen by a fixed rule (lowest mana value)".into(),
            );
        }
        Some(c)
    }

    fn add_target(&mut self, p: &BTreeMap<String, String>) -> Option<Option<u8>> {
        let Some(vt) = p.get("ValidTgts") else {
            return Some(None);
        };
        let is_xpaid = |k: &str| {
            k == "X"
                && self
                    .face
                    .svars
                    .get("X")
                    .map(|x| x == "Count$xPaid")
                    .unwrap_or(false)
        };
        let tmin = p.get("TargetMin").map(|s| s.as_str());
        let tmax = p.get("TargetMax").map(|s| s.as_str());
        let mut min: usize = match tmin.map(|s| s.parse::<usize>()) {
            None => 1,
            Some(Ok(n)) => n,
            Some(Err(_)) if tmin.map(is_xpaid).unwrap_or(false) => 0,
            Some(Err(_)) => {
                fail("variable number of targets");
                return None;
            }
        };
        let max: usize = match tmax.map(|s| s.parse::<usize>()) {
            None => 1,
            Some(Ok(n)) if n <= 5 => n,
            Some(Ok(n)) if n > 5 => {
                self.notes.push(format!(
                    "at most five targets are chosen (up to {n} allowed)"
                ));
                5
            }
            _ if tmax.map(is_xpaid).unwrap_or(false) => {
                // "X target creatures": up to five targets; effects apply to the first X.
                self.multi_x = true;
                min = 0;
                self.notes
                    .push("at most five targets are chosen for X".into());
                5
            }
            _ if min == 0
                && tmax
                    .and_then(|k| self.face.svars.get(k))
                    .map(|v| v.starts_with("Count$Valid") || v.starts_with("Count$"))
                    .unwrap_or(false) =>
            {
                // "Any number of target creatures": up to five.
                self.notes
                    .push("'any number of targets': at most five are chosen".into());
                5
            }
            _ => {
                fail("variable or large number of targets");
                return None;
            }
        };
        let optional = min == 0;
        if max > 1 {
            self.multi = max;
            self.multi_min = min;
        }
        let spec = if p.get("TargetType").map(|s| s == "Spell").unwrap_or(false) {
            TargetSpec {
                kind: TargetKind::Spell,
                filter: valid(vt)?,
                optional,
            }
        } else if p.get("TgtZone").map(|s| s == "Graveyard").unwrap_or(false) {
            TargetSpec {
                kind: TargetKind::GraveyardCard,
                filter: valid(vt)?,
                optional,
            }
        } else if (p.contains_key("TgtZone")
            && p.get("TgtZone").map(|s| s.as_str()) != Some("Battlefield"))
            || p.contains_key("TargetType")
        {
            fail(format!(
                "target zone {}",
                p.get("TgtZone")
                    .or(p.get("TargetType"))
                    .cloned()
                    .unwrap_or_default()
            ));
            return None;
        } else {
            match vt.as_str() {
                "Any" => TargetSpec {
                    kind: TargetKind::AnyTarget,
                    filter: Selector::default(),
                    optional,
                },
                "Player" => TargetSpec {
                    kind: TargetKind::Player,
                    filter: Selector::default(),
                    optional,
                },
                "Opponent" => TargetSpec {
                    kind: TargetKind::Opponent,
                    filter: Selector::default(),
                    optional,
                },
                v if v.contains("Player") || v.contains("Opponent") => {
                    // "Creature,Player": damage-style mixed targets.
                    let objs: Vec<&str> = v
                        .split(',')
                        .filter(|x| !x.starts_with("Player") && !x.starts_with("Opponent"))
                        .collect();
                    if objs
                        .iter()
                        .all(|o| matches!(*o, "Creature" | "Planeswalker" | "Battle"))
                    {
                        TargetSpec {
                            kind: TargetKind::AnyTarget,
                            filter: Selector::default(),
                            optional,
                        }
                    } else {
                        return None;
                    }
                }
                v => TargetSpec {
                    kind: TargetKind::Permanent,
                    filter: valid(v)?,
                    optional,
                },
            }
        };
        let first = self.targets.len() as u8;
        self.targets.push(spec.clone());
        // Extra targets for "up to N" / "N target": additional specs (optional beyond the minimum).
        for i in 1..max {
            let mut s2 = spec.clone();
            s2.optional = i >= min;
            self.targets.push(s2);
        }
        Some(Some(first))
    }

    fn player(&self, p: &BTreeMap<String, String>, tgt: Option<u8>) -> Option<PlayerRef> {
        if let Some(t) = tgt {
            return Some(PlayerRef::Target(t));
        }
        Some(
            match p.get("Defined").map(|s| s.as_str()).unwrap_or("You") {
                "You" => PlayerRef::You,
                "Player.Opponent" | "Opponent" | "Player.Other" => PlayerRef::EachOpponent,
                "Player" => PlayerRef::EachPlayer,
                "TargetedPlayer" | "TargetedController" | "Targeted" | "ParentTarget" => {
                    PlayerRef::Target(self.targets.len().checked_sub(1)? as u8)
                }
                "TriggeredPlayer"
                | "TriggeredActivator"
                | "TriggeredCardController"
                | "TriggeredTarget" => PlayerRef::EventPlayer,
                "Remembered" | "Player.IsRemembered" if self.iter_player => PlayerRef::Iterated,
                d => {
                    fail(format!("Defined player {d}"));
                    return None;
                }
            },
        )
    }

    fn obj(&self, p: &BTreeMap<String, String>, tgt: Option<u8>) -> Option<ObjRef> {
        if let Some(t) = tgt {
            return Some(ObjRef::Target(t));
        }
        Some(
            match p.get("Defined").map(|s| s.as_str()).unwrap_or("Self") {
                "Self" => ObjRef::This,
                "Enchanted" | "Equipped" => ObjRef::Attached,
                "Targeted" | "ParentTarget" => {
                    ObjRef::Target(self.targets.len().checked_sub(1)? as u8)
                }
                "Remembered"
                | "DelayTriggerRemembered"
                | "DelayTriggerRememberedLKI"
                | "RememberedLKI"
                    if self.remembered =>
                {
                    ObjRef::Previous
                }
                "TopOfLibrary" if self.peeked_one => ObjRef::Previous,
                "ChosenCard" => ObjRef::Chosen,
                // Block triggers: the creature that is not this one is the triggering object.
                "TriggeredAttacker" | "TriggeredAttackerLKICopy" if self.block_trigger => {
                    if self.self_trigger {
                        ObjRef::This
                    } else {
                        ObjRef::EventObject
                    }
                }
                "TriggeredBlocker" | "TriggeredBlockerLKICopy" if self.block_trigger => {
                    if self.blocker_self {
                        ObjRef::This
                    } else {
                        ObjRef::EventObject
                    }
                }
                "TriggeredCard" | "TriggeredNewCardLKICopy" | "TriggeredCardLKICopy"
                    if self.self_trigger =>
                {
                    ObjRef::This
                }
                "TriggeredCard"
                | "TriggeredSpellAbility"
                | "TriggeredCardLKICopy"
                | "TriggeredNewCardLKICopy"
                    if self.cast_trigger =>
                {
                    ObjRef::EventObject
                }
                d => {
                    fail(format!("Defined {d}"));
                    return None;
                }
            },
        )
    }

    /// Translate an API call and its SubAbility chain.
    fn effects(&mut self, body: &str, depth: u32) -> Option<Vec<Effect>> {
        let r = self.effects_inner(body, depth);
        if r.is_none() && FAIL.with(|f| f.borrow().is_none()) {
            let p = params(body);
            let api = p
                .get("AB")
                .or(p.get("SP"))
                .or(p.get("DB"))
                .cloned()
                .unwrap_or_default();
            fail(format!("effect {api} (other)"));
        }
        r
    }

    /// "Put a +1/+1 counter on a creature you control" (`Choices$` on PutCounter/GainControl):
    /// the activator (or `Chooser`) chooses the card(s) on resolution, then the effect applies to
    /// the chosen cards.
    fn inline_choice(
        &mut self,
        body: &str,
        p: &BTreeMap<String, String>,
        depth: u32,
    ) -> Option<Vec<Effect>> {
        if p.contains_key("Defined") {
            fail("inline choice with Defined");
            return None;
        }
        if self
            .face
            .svars
            .values()
            .chain(self.face.lines.iter().map(|l| &l.1))
            .any(|v| v.contains("ChosenCard"))
        {
            fail("inline choice on a card that also uses chosen cards");
            return None;
        }
        let who = match p.get("Chooser").map(|s| s.as_str()) {
            None | Some("You") => PlayerRef::You,
            Some(c) => {
                fail(format!("inline choice chooser {c}"));
                return None;
            }
        };
        if p.get("ChoiceZone")
            .map(|z| z != "Battlefield")
            .unwrap_or(false)
        {
            fail("inline choice zone");
            return None;
        }
        let filter = valid(p.get("Choices")?)?;
        let n = self.amount(p.get("ChoiceAmount"), 1)?;
        let min = match p.get("MinChoiceAmount") {
            Some(m) => self.amount(Some(m), 0)?,
            None => n.clone(),
        };
        // The same line, acting on the chosen cards.
        let rest: Vec<&str> = body
            .split(" | ")
            .filter(|part| {
                let k = part.split('$').next().unwrap_or("").trim();
                !matches!(
                    k,
                    "Choices"
                        | "ChoiceZone"
                        | "ChoiceAmount"
                        | "MinChoiceAmount"
                        | "Chooser"
                        | "ChoiceTitle"
                        | "ChoicesDesc"
                )
            })
            .collect();
        let body2 = format!("{} | Defined$ ChosenCard", rest.join(" | "));
        let choose = Effect::ChooseCards {
            who,
            zone: "battlefield".into(),
            filter,
            n,
            min,
            own: false,
            of: None,
            each_type: vec![],
            random: false,
            harmful: false,
            remember: false,
        };
        let mut out = self.effects_inner(&body2, depth + 1)?;
        // The choice belongs to the line itself: inside its condition / "you may" wrapper.
        fn insert(effs: &mut Vec<Effect>, c: Effect) {
            match effs.first_mut() {
                Some(Effect::If {
                    effects, otherwise, ..
                }) if otherwise.is_empty() => insert(effects, c),
                Some(Effect::May { effects })
                | Some(Effect::PayThen { effects, .. })
                | Some(Effect::Unless { effects, .. }) => insert(effects, c),
                _ => {
                    effs.insert(0, c);
                    mark_choice_harm(effs);
                }
            }
        }
        insert(&mut out, choose);
        Some(out)
    }

    fn effects_inner(&mut self, body: &str, depth: u32) -> Option<Vec<Effect>> {
        if depth > 8 {
            return None;
        }
        let mut p = params(body);
        let replace_dying = p.remove("ReplaceDyingDefined");
        let enter_transformed = p.remove("Transformed");
        let api = p.get("AB").or(p.get("SP")).or(p.get("DB"))?.clone();
        if !p.contains_key("AB")
            && ["IsPresent", "PlayerTurn", "CheckSVar"]
                .iter()
                .any(|k| p.contains_key(*k))
        {
            // Activation restrictions are only translated for activated abilities.
            fail("restriction on a spell or sub-ability");
            return None;
        }
        if matches!(api.as_str(), "PutCounter" | "GainControl")
            && p.contains_key("Choices")
            && !p.contains_key("ValidTgts")
        {
            return self.inline_choice(body, &p, depth);
        }
        let mut out = vec![];
        let tgt;
        let n_targets_before = self.targets.len();
        self.parent_target = n_targets_before.checked_sub(1).map(|x| x as u8);
        let mut peek_one = false;
        macro_rules! allow {
            ($($k:expr),*) => { known_or_fail(&p, &[$($k,)* "Condition", "ConditionDefined", "ConditionCheckSVar", "PlayerTurn", "IsPresent", "PresentCompare", "AdditionalDescription", "ConditionDescription", "NoReveal", "RememberMilled", "RememberTokens", "RememberSacrificed", "RememberDiscarded", "RememberDestroyed", "RememberDamaged", "TargetUnique", "Shuffle", "ConditionSVarCompare", "ConditionPresent", "ConditionCompare", "CheckSVar", "SVarCompare", "ActivationLimit", "ActivationPhases", "RememberChanged", "RememberLKI", "RememberTargets", "Optional", "ValidTgts", "TargetMin", "TargetMax", "Defined", "OptionalDecider", "ActivationZone", "SorcerySpeed", "TgtZone", "TargetType", "UnlessCost", "UnlessPayer", "UnlessSwitched"])? };
        }
        match api.as_str() {
            "Draw" => {
                allow!("NumCards");
                tgt = self.add_target(&p)?;
                out.push(Effect::Draw {
                    who: self.player(&p, tgt)?,
                    n: self.amount(p.get("NumCards"), 1)?,
                });
            }
            "GainLife" => {
                allow!("LifeAmount");
                tgt = self.add_target(&p)?;
                out.push(Effect::GainLife {
                    who: self.player(&p, tgt)?,
                    n: self.amount(p.get("LifeAmount"), 1)?,
                });
            }
            "LoseLife" => {
                allow!("LifeAmount");
                tgt = self.add_target(&p)?;
                out.push(Effect::LoseLife {
                    who: self.player(&p, tgt)?,
                    n: self.amount(p.get("LifeAmount"), 1)?,
                });
            }
            "DealDamage" if p.contains_key("DamageSource") => {
                // "It deals damage equal to its power to ...": another object is the source.
                allow!("NumDmg", "DamageSource");
                let from = match p.get("DamageSource").map(|s| s.as_str()) {
                    Some("Targeted") | Some("ParentTarget") => {
                        ObjRef::Target(self.targets.len().checked_sub(1)? as u8)
                    }
                    Some("Self") => ObjRef::This,
                    Some("Remembered") if self.remembered => ObjRef::Previous,
                    Some("ChosenCard") => ObjRef::Chosen,
                    Some(d) => {
                        fail(format!("damage source {d}"));
                        return None;
                    }
                    None => ObjRef::This,
                };
                // The amount may refer to the source's power ("Targeted$CardPower" of the parent).
                let n = self.amount(p.get("NumDmg"), 1)?;
                tgt = self.add_target(&p)?;
                let to = match tgt {
                    Some(t) => DamageTo::Target(t),
                    None => DamageTo::Players(self.player(&p, None)?),
                };
                out.push(Effect::DamageFrom { from, to, n });
            }
            "DealDamage" if p.contains_key("DividedAsYouChoose") => {
                allow!("NumDmg", "DividedAsYouChoose");
                tgt = self.add_target(&p)?;
                let n = self.amount(p.get("NumDmg"), 1)?;
                let Some(t) = tgt else {
                    fail("divided damage without targets");
                    return None;
                };
                let count = self.multi.max(1) as u8;
                self.multi = 0;
                self.notes.push(
                    "divided damage is assigned by a fixed rule: lethal damage to creatures in order, the rest to the last target".into(),
                );
                out.push(Effect::DamageDivided { first: t, count, n });
            }
            "DealDamage" => {
                allow!("NumDmg");
                tgt = self.add_target(&p)?;
                let n = self.amount(p.get("NumDmg"), 1)?;
                let defined_obj = matches!(
                    p.get("Defined").map(|s| s.as_str()),
                    Some(
                        "TriggeredAttacker"
                            | "TriggeredBlocker"
                            | "TriggeredAttackerLKICopy"
                            | "TriggeredBlockerLKICopy"
                            | "TriggeredCard"
                            | "TriggeredCardLKICopy"
                            | "Remembered"
                            | "Enchanted"
                            | "Equipped"
                            | "ChosenCard"
                    )
                ) && !(self.iter_player
                    && !self.remembered
                    && p.get("Defined").map(|d| d == "Remembered").unwrap_or(false));
                match tgt {
                    Some(t) => out.push(Effect::DamageTarget { target: t, n }),
                    None if defined_obj => out.push(Effect::DamageFrom {
                        from: ObjRef::This,
                        to: crate::script::DamageTo::Objects(self.obj(&p, None)?),
                        n,
                    }),
                    None => out.push(Effect::DamagePlayers {
                        who: self.player(&p, None)?,
                        n,
                    }),
                }
            }
            "DamageAll" => {
                allow!("NumDmg", "ValidCards", "ValidPlayers");
                let n = self.amount(p.get("NumDmg"), 1)?;
                if let Some(vc) = p.get("ValidCards") {
                    out.push(Effect::DamageEach {
                        filter: valid(vc)?,
                        n: n.clone(),
                    });
                }
                if let Some(vp) = p.get("ValidPlayers") {
                    let who = match vp.as_str() {
                        "Player" => PlayerRef::EachPlayer,
                        "Player.Opponent" => PlayerRef::EachOpponent,
                        _ => return None,
                    };
                    out.push(Effect::DamagePlayers { who, n });
                }
            }
            "Destroy" => {
                allow!("NoRegen");
                tgt = self.add_target(&p)?;
                out.push(Effect::Destroy {
                    what: self.obj(&p, tgt)?,
                });
            }
            "DestroyAll" => {
                allow!("ValidCards", "NoRegen");
                out.push(Effect::Destroy {
                    what: ObjRef::Each(valid(p.get("ValidCards")?)?),
                });
            }
            "Untap" if p.contains_key("UntapUpTo") => {
                allow!("UntapUpTo", "UntapType", "Amount");
                let filter = valid(
                    p.get("UntapType")
                        .map(|s| s.as_str())
                        .unwrap_or("Permanent"),
                )?;
                self.notes
                    .push("'untap up to N': your tapped ones are chosen by a fixed rule".into());
                out.push(Effect::UntapUpTo {
                    filter,
                    n: self.amount(p.get("Amount"), 1)?,
                });
            }
            "Tap" | "Untap" => {
                allow!();
                tgt = self.add_target(&p)?;
                let what = self.obj(&p, tgt)?;
                out.push(if api == "Tap" {
                    Effect::Tap { what }
                } else {
                    Effect::Untap { what }
                });
            }
            "UntapAll" | "TapAll" => {
                allow!("ValidCards");
                let what = ObjRef::Each(valid(p.get("ValidCards")?)?);
                out.push(if api == "TapAll" {
                    Effect::Tap { what }
                } else {
                    Effect::Untap { what }
                });
            }
            "Reveal" => {
                allow!(
                    "RevealValid",
                    "AnyNumber",
                    "Random",
                    "NumCards",
                    "RememberRevealed"
                );
                tgt = self.add_target(&p)?;
                let who = match (tgt, p.get("Defined").map(|s| s.as_str())) {
                    (Some(_), _) => self.player(&p, tgt)?,
                    (None, None) | (None, Some("You")) => PlayerRef::You,
                    (None, Some(d)) => {
                        fail(format!("reveal by {d}"));
                        return None;
                    }
                };
                let rule = if p.get("Random").map(|s| s == "True").unwrap_or(false) {
                    "random"
                } else if p.get("AnyNumber").map(|s| s == "True").unwrap_or(false) {
                    self.notes
                        .push("'reveal any number': all matching cards are revealed".into());
                    "all"
                } else {
                    if who == PlayerRef::You {
                        self.notes.push(
                            "the revealed card is chosen by a fixed rule: highest mana value"
                                .into(),
                        );
                    } else {
                        fail("reveal chosen by another player");
                        return None;
                    }
                    "one"
                };
                let filter = match p.get("RevealValid") {
                    Some(v) => valid(v)?,
                    None => Selector::default(),
                };
                out.push(Effect::RevealFromHand {
                    who,
                    filter,
                    n: self.amount(p.get("NumCards"), 1)?,
                    rule: rule.into(),
                });
            }
            "RevealHand" => {
                allow!("RememberRevealed", "Look");
                tgt = self.add_target(&p)?;
                let who = match (tgt, p.get("Defined").map(|s| s.as_str())) {
                    (Some(_), _) | (None, Some("Targeted")) => PlayerRef::Target(
                        tgt.or(self.targets.len().checked_sub(1).map(|x| x as u8))?,
                    ),
                    (None, None) | (None, Some("You")) => PlayerRef::You,
                    (None, Some(d)) => {
                        fail(format!("reveal hand of {d}"));
                        return None;
                    }
                };
                out.push(Effect::RevealHand { who });
            }
            "Protection" => {
                allow!("Gains", "Choices");
                tgt = self.add_target(&p)?;
                let what = self.obj(&p, tgt)?;
                let (color, chosen) = match p.get("Gains").map(|s| s.as_str()) {
                    Some("Choice")
                        if p.get("Choices").map(|c| c == "AnyColor").unwrap_or(false) =>
                    {
                        self.notes.push(
                            "the protection color is chosen by a fixed rule: the most common color among opponents' permanents".into(),
                        );
                        (None, false)
                    }
                    Some("ChosenColor") => (None, true),
                    Some(c) => match mtg_cards::Color::ALL.iter().find(|x| {
                        format!("{x:?}").to_lowercase()
                            == match c {
                                "white" => "w",
                                "blue" => "u",
                                "black" => "b",
                                "red" => "r",
                                "green" => "g",
                                _ => "?",
                            }
                    }) {
                        Some(x) => (Some(*x), false),
                        None => {
                            fail(format!("protection from {c}"));
                            return None;
                        }
                    },
                    None => {
                        fail("protection gains");
                        return None;
                    }
                };
                out.push(Effect::GainProtection {
                    what,
                    color,
                    chosen,
                });
            }
            "ChooseColor" | "ChooseType" => {
                allow!("Type", "AILogic");
                if p.get("Defined").map(|d| d != "You").unwrap_or(false)
                    || (api == "ChooseType"
                        && p.get("Type").map(|t| t != "Creature").unwrap_or(true))
                {
                    fail(format!("api {api}"));
                    return None;
                }
                self.notes.push(format!(
                    "the {} is chosen by a fixed rule: the most common one among your cards",
                    if api == "ChooseType" {
                        "creature type"
                    } else {
                        "color"
                    }
                ));
                out.push(Effect::ChooseForSource {
                    what: if api == "ChooseType" { "type" } else { "color" }.into(),
                });
            }
            "FlipCoin" => {
                allow!("WinSubAbility", "LoseSubAbility");
                if p.get("Defined").map(|d| d != "You").unwrap_or(false) {
                    fail("coin flip by another player");
                    return None;
                }
                tgt = self.add_target(&p)?;
                let _ = tgt;
                let branch = |me: &mut Self, key: &str| -> Option<Vec<Effect>> {
                    match p.get(key) {
                        None => Some(vec![]),
                        Some(n) => {
                            let body = me.face.svars.get(n)?.clone();
                            me.effects(&body, depth + 1)
                        }
                    }
                };
                let win = branch(self, "WinSubAbility")?;
                let lose = branch(self, "LoseSubAbility")?;
                out.push(Effect::FlipCoin { win, lose });
            }
            "Branch" => {
                // "If <condition>, A. Otherwise, B."
                allow!(
                    "BranchConditionSVar",
                    "BranchConditionSVarCompare",
                    "TrueSubAbility",
                    "FalseSubAbility"
                );
                tgt = self.add_target(&p)?;
                let _ = tgt;
                let mut q: BTreeMap<String, String> = BTreeMap::new();
                q.insert("CheckSVar".into(), p.get("BranchConditionSVar")?.clone());
                q.insert(
                    "SVarCompare".into(),
                    p.get("BranchConditionSVarCompare")
                        .cloned()
                        .unwrap_or_else(|| "GE1".into()),
                );
                // The SVar may be written inline ("Count$CardCounters.X").
                let sv = p.get("BranchConditionSVar")?;
                let face_has = self.face.svars.contains_key(sv);
                let condition = if face_has {
                    condition(&q, self.face)?
                } else {
                    let (min, max) = {
                        let s = q.get("SVarCompare")?.as_str();
                        let (op, n) = s.split_at(2);
                        let n: u32 = n.parse().ok()?;
                        match op {
                            "GE" => (n, None),
                            "EQ" => (n, Some(n)),
                            "LE" => (0, Some(n)),
                            "LT" => (0, Some(n.checked_sub(1)?)),
                            "GT" => (n + 1, None),
                            _ => return None,
                        }
                    };
                    Some(Condition::AmountIn {
                        amount: svar_amount(sv)?,
                        min,
                        max,
                    })
                }?;
                let branch = |me: &mut Self, key: &str| -> Option<Vec<Effect>> {
                    match p.get(key) {
                        None => Some(vec![]),
                        Some(n) => {
                            let body = me.face.svars.get(n)?.clone();
                            me.effects(&body, depth + 1)
                        }
                    }
                };
                let then = branch(self, "TrueSubAbility")?;
                let otherwise = branch(self, "FalseSubAbility")?;
                out.push(Effect::If {
                    condition,
                    effects: then,
                    otherwise,
                });
            }
            "Debuff" => {
                allow!("Keywords");
                if p.contains_key("Duration") {
                    fail("debuff duration");
                    return None;
                }
                let mut kws = vec![];
                for w in p.get("Keywords")?.split(" & ") {
                    match Keyword::parse(w.trim()) {
                        Some(k) => kws.push(k),
                        None => {
                            fail(format!("debuff keyword {w}"));
                            return None;
                        }
                    }
                }
                tgt = self.add_target(&p)?;
                let what = self.obj(&p, tgt)?;
                self.notes.push(
                    "'loses <keyword>' wins over keywords granted later this turn (timestamps not tracked)".into(),
                );
                out.push(Effect::LoseKeywords {
                    what,
                    keywords: kws,
                });
            }
            "RollDice" => {
                allow!("Sides", "ResultSVar", "ResultSubAbilities");
                let sides: u32 = p.get("Sides").map(|s| s.parse().ok()).unwrap_or(Some(20))?;
                if p.contains_key("Amount") {
                    fail("roll several dice");
                    return None;
                }
                let mut results = vec![];
                if let Some(rs) = p.get("ResultSubAbilities") {
                    for part in rs.split(',') {
                        let (range, name) = part.trim().split_once(':')?;
                        let (lo, hi) = match range.split_once('-') {
                            Some((a, b)) => (a.parse().ok()?, b.parse().ok()?),
                            None => {
                                let v: i32 = range.parse().ok()?;
                                (v, v)
                            }
                        };
                        let body = self.face.svars.get(name.trim())?.clone();
                        results.push((lo, hi, self.effects(&body, depth + 1)?));
                    }
                }
                if let Some(v) = p.get("ResultSVar") {
                    self.roll_svar = Some(v.clone());
                }
                out.push(Effect::RollDice { sides, results });
            }
            "DayTime" => {
                allow!("Value");
                match p.get("Value").map(|s| s.as_str()) {
                    Some("Day") => out.push(Effect::SetDay(true)),
                    Some("Night") => out.push(Effect::SetDay(false)),
                    v => {
                        fail(format!("DayTime {}", v.unwrap_or("")));
                        return None;
                    }
                }
            }
            "Amass" => {
                allow!("Type", "Num");
                let ty = p.get("Type").map(|s| s.as_str()).unwrap_or("Zombie");
                if !is_subtype(ty) {
                    fail(format!("amass type {ty}"));
                    return None;
                }
                out.push(Effect::Amass {
                    token: TokenSpec {
                        name: format!("{ty} Army"),
                        power: Some(0),
                        toughness: Some(0),
                        type_line: format!("Creature — {ty} Army"),
                        colors: "B".into(),
                        keywords: vec![],
                        text: String::new(),
                    },
                    n: self.amount(p.get("Num"), 1)?,
                });
            }
            "PeekAndReveal" => {
                allow!(
                    "PeekAmount",
                    "RememberRevealed",
                    "RememberPeeked",
                    "NoPeek",
                    "NoReveal",
                    "RevealValid",
                    "RevealOptional"
                );
                if p.get("Defined").map(|d| d != "You").unwrap_or(false)
                    || p.contains_key("ValidTgts")
                {
                    fail("PeekAndReveal of another player");
                    return None;
                }
                let n = self.amount(p.get("PeekAmount"), 1)?;
                let filter = match p.get("RevealValid") {
                    Some(v) => Some(valid(v)?),
                    None => None,
                };
                peek_one = n == Amount::N(1);
                out.push(Effect::PeekTop { n, filter });
            }
            "CopySpellAbility" => {
                // "Copy target spell" / "copy that spell": the copy keeps the original's targets.
                allow!(
                    "Amount",
                    "MayChooseTarget",
                    "Controller",
                    "AILogic",
                    "TgtPrompt"
                );
                match p.get("Controller").map(|s| s.as_str()) {
                    None | Some("You") => {}
                    Some(c) => {
                        fail(format!("copy controlled by {c}"));
                        return None;
                    }
                }
                tgt = self.add_target(&p)?;
                let what = match tgt {
                    Some(t) => {
                        if self.targets[t as usize].kind != TargetKind::Spell {
                            fail("copy of a non-spell");
                            return None;
                        }
                        ObjRef::Target(t)
                    }
                    None => match self.obj(&p, None)? {
                        ObjRef::EventObject => ObjRef::EventObject,
                        _ => {
                            fail("copy of a defined spell");
                            return None;
                        }
                    },
                };
                if p.contains_key("MayChooseTarget") {
                    self.notes.push(
                        "spell copies keep the original's targets (new targets are not chosen)"
                            .into(),
                    );
                }
                out.push(Effect::CopySpell {
                    what,
                    n: self.amount(p.get("Amount"), 1)?,
                });
            }
            "Counter" => {
                allow!("UnlessCost", "Destination");
                let exile = match p.get("Destination").map(|s| s.as_str()) {
                    None | Some("Graveyard") => false,
                    Some("Exile") => true,
                    Some(d) => {
                        fail(format!("counter to {d}"));
                        return None;
                    }
                };
                let unless = match p.get("UnlessCost") {
                    Some(u) => {
                        let c = mana_cost(u).filter(|_| {
                            u.split_whitespace().all(|t| {
                                t.chars()
                                    .all(|ch| ch.is_ascii_digit() || "WUBRGC".contains(ch))
                            })
                        });
                        match c {
                            Some(c) => Some(c),
                            None => {
                                fail("UnlessCost (non-mana)");
                                return None;
                            }
                        }
                    }
                    None => None,
                };
                let t = self.add_target(&p)?.or_else(|| None)?;
                if unless.is_some() {
                    self.notes.push(
                        "'unless its controller pays': the controller pays whenever able".into(),
                    );
                }
                out.push(Effect::CounterSpell {
                    target: t,
                    unless,
                    exile,
                });
            }
            "Mill" => {
                allow!("NumCards");
                tgt = self.add_target(&p)?;
                out.push(Effect::Mill {
                    who: self.player(&p, tgt)?,
                    n: self.amount(p.get("NumCards"), 1)?,
                });
            }
            "Scry" => {
                allow!("ScryNum");
                out.push(Effect::Scry {
                    n: p.get("ScryNum")
                        .map(|s| s.parse().ok())
                        .unwrap_or(Some(1))?,
                });
            }
            "Surveil" => {
                allow!("Amount");
                out.push(Effect::Surveil {
                    n: p.get("Amount").map(|s| s.parse().ok()).unwrap_or(Some(1))?,
                });
            }
            "Discard"
                if matches!(
                    p.get("Mode").map(|s| s.as_str()),
                    Some("RevealYouChoose")
                        | Some("Random")
                        | Some("RevealDiscardAll")
                        | Some("LookYouChoose")
                        | Some("YouChoose")
                ) =>
            {
                allow!("NumCards", "Mode", "DiscardValid", "AnyNumber");
                if p.contains_key("AnyNumber") {
                    fail("discard any number");
                    return None;
                }
                tgt = self.add_target(&p)?;
                let rule = match p.get("Mode").map(|s| s.as_str()) {
                    Some("Random") => "random",
                    Some("RevealDiscardAll") => "all",
                    _ => {
                        self.notes.push(
                            "the discarded card is chosen by a fixed rule: highest mana value"
                                .into(),
                        );
                        "you"
                    }
                };
                let filter = match p.get("DiscardValid") {
                    Some(v) => valid(v)?,
                    None => Selector::default(),
                };
                out.push(Effect::DiscardSelected {
                    who: self.player(&p, tgt)?,
                    filter,
                    n: self.amount(p.get("NumCards"), 1)?,
                    rule: rule.into(),
                });
            }
            "Discard" => {
                allow!("NumCards", "Mode");
                if p.get("Mode").map(|m| m == "Hand").unwrap_or(false) {
                    // "Discards their hand."
                    tgt = self.add_target(&p)?;
                    out.push(Effect::Discard {
                        who: self.player(&p, tgt)?,
                        n: Amount::N(99),
                    });
                } else if p.get("Mode").map(|m| m != "TgtChoose").unwrap_or(false) {
                    fail(format!(
                        "discard mode {}",
                        p.get("Mode").cloned().unwrap_or_default()
                    ));
                    return None;
                } else {
                    tgt = self.add_target(&p)?;
                    let n = self.amount(p.get("NumCards"), 1)?;
                    if p.get("Optional").map(|o| o == "True").unwrap_or(false) && n != Amount::N(1)
                    {
                        self.notes
                            .push("'discard up to N': either N cards or none are discarded".into());
                    }
                    out.push(Effect::Discard {
                        who: self.player(&p, tgt)?,
                        n,
                    });
                }
            }
            "Sacrifice" => {
                allow!("SacValid", "Amount");
                tgt = self.add_target(&p)?;
                let sv = p.get("SacValid").map(|s| s.as_str()).unwrap_or("Card.Self");
                if sv == "Card.Self"
                    || sv == "Self"
                    || (p.get("Defined").map(|d| d == "Self").unwrap_or(false)
                        && !p.contains_key("SacValid"))
                {
                    out.push(Effect::SacrificeObj { what: ObjRef::This });
                    if let Some(sub) = p.get("SubAbility") {
                        let body = self.face.svars.get(sub)?.clone();
                        out.extend(self.effects(&body, depth + 1)?);
                    }
                    return Some(out);
                }
                out.push(Effect::Sacrifice {
                    who: self.player(&p, tgt)?,
                    filter: valid(sv)?,
                    n: self.amount(p.get("Amount"), 1)?,
                });
            }
            "PutCounter"
                if matches!(
                    p.get("CounterType").map(|s| s.as_str()),
                    Some("ENERGY") | Some("EXPERIENCE") | Some("TICKET") | Some("RAD")
                ) =>
            {
                // "You get {E}{E}": counters on a player.
                allow!("CounterType", "CounterNum");
                tgt = self.add_target(&p)?;
                let who = match (tgt, p.get("Defined").map(|s| s.as_str())) {
                    (Some(_), _) => self.player(&p, tgt)?,
                    (None, None) | (None, Some("You")) => PlayerRef::You,
                    (None, Some("Player")) => PlayerRef::EachPlayer,
                    (None, Some("Opponent")) => PlayerRef::EachOpponent,
                    (None, Some(d)) => {
                        fail(format!("player counters for {d}"));
                        return None;
                    }
                };
                out.push(Effect::PlayerCounters {
                    who,
                    counter: p.get("CounterType")?.clone(),
                    n: self.amount(p.get("CounterNum"), 1)?,
                });
            }
            "PutCounter"
                if p.get("CounterType")
                    .map(|s| s != "P1P1" && s != "M1M1" && s != "LOYALTY")
                    .unwrap_or(false) =>
            {
                allow!("CounterType", "CounterNum");
                tgt = self.add_target(&p)?;
                out.push(Effect::AddNamedCounters {
                    what: self.obj(&p, tgt)?,
                    counter: p.get("CounterType")?.to_lowercase(),
                    n: self.amount(p.get("CounterNum"), 1)?,
                });
            }
            "PutCounter" if p.contains_key("Monstrosity") => {
                allow!("Monstrosity");
                out.push(Effect::Monstrosity {
                    n: self.amount(p.get("Monstrosity"), 1)?,
                });
            }
            "PutCounter" if p.contains_key("DividedAsYouChoose") => {
                allow!("CounterType", "CounterNum", "DividedAsYouChoose");
                let kind = match p.get("CounterType").map(|s| s.as_str()) {
                    Some("P1P1") => CounterKind::PlusOne,
                    Some("M1M1") => CounterKind::MinusOne,
                    _ => {
                        fail("divided counters type");
                        return None;
                    }
                };
                tgt = self.add_target(&p)?;
                let Some(t) = tgt else {
                    fail("divided counters without targets");
                    return None;
                };
                self.multi = 0;
                self.notes
                    .push("divided counters all go on the first target (fixed rule)".into());
                out.push(Effect::AddCounters {
                    what: ObjRef::Target(t),
                    kind,
                    n: self.amount(p.get("CounterNum"), 1)?,
                });
            }
            // "This becomes a copy of target X [until end of turn]" (CR 707.2). Exceptions
            // (new types, keeping this ability, a new name...) are not supported.
            "Clone" => {
                allow!(
                    "Duration",
                    "Optional",
                    "TgtPrompt",
                    "ValidTgtsDesc",
                    "CloneTarget",
                    "AddTypes",
                    "AddKeywords",
                    "SetPower",
                    "SetToughness",
                    "NonLegendary",
                    "NewName"
                );
                let mods = copy_mods(&p)?;
                let until_eot = match p.get("Duration").map(|s| s.as_str()) {
                    None => false,
                    Some("UntilEndOfTurn") => true,
                    Some(d) => {
                        fail(format!("clone duration {d}"));
                        return None;
                    }
                };
                if !matches!(
                    p.get("CloneTarget").map(|s| s.as_str()),
                    None | Some("Self")
                ) {
                    fail(format!(
                        "clone onto {}",
                        p.get("CloneTarget").cloned().unwrap_or_default()
                    ));
                    return None;
                }
                if p.get("TgtZone")
                    .map(|z| z != "Battlefield")
                    .unwrap_or(false)
                    || p.contains_key("TargetMax")
                {
                    fail("clone of a card outside the battlefield or several targets");
                    return None;
                }
                let of = if p.contains_key("ValidTgts") {
                    tgt = self.add_target(&p)?;
                    ObjRef::Target(tgt?)
                } else {
                    tgt = None;
                    match p.get("Defined").map(|s| s.as_str()) {
                        Some(_) => {
                            let o = self.obj(&p, None)?;
                            if o == ObjRef::This {
                                fail("clone of itself");
                                return None;
                            }
                            o
                        }
                        None => {
                            fail("clone without a target");
                            return None;
                        }
                    }
                };
                let _ = tgt;
                let what = ObjRef::This;
                let e = Effect::BecomeCopy {
                    what,
                    of,
                    until_eot,
                    mods,
                };
                if p.get("Optional").map(|s| s == "True").unwrap_or(false) {
                    out.push(Effect::May { effects: vec![e] });
                } else {
                    out.push(e);
                }
            }
            // Connive N (CR 701.50): draw N, discard N, then a +1/+1 counter on the conniving
            // creature for each nonland card discarded.
            "Connive" => {
                allow!("ConniveNum", "ValidTgtsDesc");
                if p.contains_key("ValidTgts") {
                    if !p
                        .get("ValidTgts")
                        .map(|v| v.contains("YouCtrl"))
                        .unwrap_or(false)
                    {
                        fail("connive by a creature you may not control");
                        return None;
                    }
                    if p.contains_key("TargetMax") {
                        fail("connive with several targets");
                        return None;
                    }
                    tgt = self.add_target(&p)?;
                } else if !matches!(p.get("Defined").map(|s| s.as_str()), None | Some("Self")) {
                    tgt = None;
                    fail(format!(
                        "connive Defined {}",
                        p.get("Defined").cloned().unwrap_or_default()
                    ));
                    return None;
                } else {
                    tgt = None;
                }
                let what = self.obj(&p, tgt)?;
                let n = self.amount(p.get("ConniveNum"), 1)?;
                out.push(Effect::Draw {
                    who: PlayerRef::You,
                    n: n.clone(),
                });
                out.push(Effect::Discard {
                    who: PlayerRef::You,
                    n,
                });
                out.push(Effect::AddCounters {
                    what,
                    kind: CounterKind::PlusOne,
                    n: Amount::PreviousNonland,
                });
            }
            "PutCounter" => {
                allow!("CounterType", "CounterNum");
                let kind = match p.get("CounterType").map(|s| s.as_str()) {
                    Some("P1P1") => CounterKind::PlusOne,
                    Some("M1M1") => CounterKind::MinusOne,
                    _ => {
                        fail(format!(
                            "counter type {}",
                            p.get("CounterType").cloned().unwrap_or_default()
                        ));
                        return None;
                    }
                };
                tgt = self.add_target(&p)?;
                out.push(Effect::AddCounters {
                    what: self.obj(&p, tgt)?,
                    kind,
                    n: self.amount(p.get("CounterNum"), 1)?,
                });
            }
            "PutCounterAll" => {
                allow!("CounterType", "CounterNum", "ValidCards");
                let kind = match p.get("CounterType").map(|s| s.as_str()) {
                    Some("P1P1") => CounterKind::PlusOne,
                    Some("M1M1") => CounterKind::MinusOne,
                    _ => {
                        fail("counter type (all)");
                        return None;
                    }
                };
                out.push(Effect::AddCounters {
                    what: ObjRef::Each(valid(p.get("ValidCards")?)?),
                    kind,
                    n: self.amount(p.get("CounterNum"), 1)?,
                });
            }
            "Effect" => {
                // Temporary (until end of turn) or permanent (emblem) continuous effects.
                allow!(
                    "StaticAbilities",
                    "ReplacementEffects",
                    "Triggers",
                    "Duration",
                    "RememberObjects",
                    "ExileOnMoved",
                    "ForgetOnMoved",
                    "Name",
                    "Image",
                    "Planeswalker",
                    "Ultimate",
                    "AILogic"
                );
                tgt = self.add_target(&p)?;
                let mut until_next_turn = false;
                let until_eot = match p.get("Duration").map(|s| s.as_str()) {
                    None => !p
                        .get("Name")
                        .map(|n| n.starts_with("Emblem"))
                        .unwrap_or(false),
                    Some("Permanent") => false,
                    Some("UntilYourNextTurn") => {
                        until_next_turn = true;
                        false
                    }
                    Some(d) => {
                        fail(format!("Effect duration {d}"));
                        return None;
                    }
                };
                let remember = match p.get("RememberObjects").map(|s| s.as_str()) {
                    None => None,
                    Some("Targeted") => Some(ObjRef::Target(
                        tgt.or(self.targets.len().checked_sub(1).map(|x| x as u8))?,
                    )),
                    Some("Remembered") if self.remembered => Some(ObjRef::Previous),
                    Some("Self") => Some(ObjRef::This),
                    Some("ChosenCard") => Some(ObjRef::Chosen),
                    Some(r) => {
                        fail(format!("Effect remembers {r}"));
                        return None;
                    }
                };
                let mut statics = vec![];
                for name in p
                    .get("Triggers")
                    .map(|s| s.as_str())
                    .unwrap_or("")
                    .split(',')
                    .filter(|x| !x.is_empty())
                {
                    statics.push(translate_effect_trigger(self.face, name.trim())?);
                }
                for name in p
                    .get("ReplacementEffects")
                    .map(|s| s.as_str())
                    .unwrap_or("")
                    .split(',')
                    .filter(|x| !x.is_empty())
                {
                    let mut rp = params(self.face.svars.get(name.trim())?);
                    // The effect's replacements work from the command zone (where effects live).
                    if rp
                        .get("ActiveZones")
                        .map(|z| z == "Command")
                        .unwrap_or(false)
                    {
                        rp.remove("ActiveZones");
                    }
                    let mut tmp = FaceDef::default();
                    replacement_line(&rp, self.face, &mut tmp)?;
                    match (tmp.statics.pop(), tmp.statics.is_empty()) {
                        (Some(st @ StaticDef::DamageMod { .. }), true) => statics.push(st),
                        _ => {
                            fail("Effect replacement other than damage");
                            return None;
                        }
                    }
                }
                for name in p
                    .get("StaticAbilities")
                    .map(|s| s.as_str())
                    .unwrap_or("")
                    .split(',')
                    .filter(|x| !x.is_empty())
                {
                    let body = self.face.svars.get(name.trim())?;
                    let sp = params(body);
                    let mut tmp = FaceDef::default();
                    static_line(&sp, self.face, &mut tmp)?;
                    if tmp.keywords != KeywordSet::default() || tmp.statics.len() != 1 {
                        fail("Effect static on the effect itself");
                        return None;
                    }
                    let st = match tmp.statics.pop().unwrap() {
                        StaticDef::Anthem {
                            filter,
                            power,
                            toughness,
                            keywords,
                        } => StaticDef::Buff {
                            scope: crate::behavior::BuffScope::Matching(Selector {
                                all_types: filter.types.clone(),
                                subtypes: filter.subtypes.clone(),
                                controller: filter.you_control.then_some(Who::You),
                                other: filter.other,
                                ..Default::default()
                            }),
                            power: Amount::N(power),
                            toughness: Amount::N(toughness),
                            negate: (false, false),
                            keywords,
                        },
                        st @ (StaticDef::Buff {
                            scope: crate::behavior::BuffScope::Matching(_),
                            ..
                        }
                        | StaticDef::CantBlockBy { .. }
                        | StaticDef::Restrict {
                            scope: crate::behavior::BuffScope::Matching(_),
                            ..
                        }) => st,
                        other => {
                            fail(format!(
                                "Effect static {}",
                                format!("{other:?}")
                                    .split([' ', '{', '('])
                                    .next()
                                    .unwrap_or("")
                            ));
                            return None;
                        }
                    };
                    statics.push(st);
                }
                out.push(Effect::TempStatic {
                    statics,
                    remember,
                    until_eot,
                    until_next_turn,
                });
            }
            "CopyPermanent" => {
                allow!(
                    "NumCopies",
                    "TokenTapped",
                    "AtEOT",
                    "PumpKeywords",
                    "AddKeywords",
                    "NonLegendary",
                    "RememberTokens",
                    "Controller"
                );
                if p.get("Controller").map(|c| c != "You").unwrap_or(false) {
                    fail("copy for another controller");
                    return None;
                }
                tgt = self.add_target(&p)?;
                let what = self.obj(&p, tgt)?;
                let haste = match p
                    .get("PumpKeywords")
                    .or(p.get("AddKeywords"))
                    .map(|s| s.as_str())
                {
                    None => false,
                    Some("Haste") => true,
                    Some(k) => {
                        fail(format!("copy keywords {k}"));
                        return None;
                    }
                };
                if p.contains_key("AddKeywords") && !p.contains_key("AtEOT") {
                    self.notes
                        .push("a copy's added haste lasts until end of turn".into());
                }
                let at_eot = match p.get("AtEOT").map(|s| s.as_str()) {
                    None => None,
                    Some("Exile") => Some("exile".to_string()),
                    Some("Sacrifice") => Some("sacrifice".to_string()),
                    Some(o) => {
                        fail(format!("copy AtEOT {o}"));
                        return None;
                    }
                };
                out.push(Effect::CopyToken {
                    what,
                    n: self.amount(p.get("NumCopies"), 1)?,
                    tapped: p.get("TokenTapped").map(|s| s == "True").unwrap_or(false),
                    haste,
                    nonlegendary: p.get("NonLegendary").map(|s| s == "True").unwrap_or(false),
                    at_eot,
                });
            }
            "GainControl" => {
                allow!("LoseControl", "Untap", "AddKWs", "NewController");
                if p.get("NewController").map(|s| s != "You").unwrap_or(false) {
                    fail("control given to another player");
                    return None;
                }
                let until_eot = match p.get("LoseControl").map(|s| s.as_str()) {
                    None => false,
                    Some("EOT") => true,
                    Some(l) => {
                        fail(format!("LoseControl {l}"));
                        return None;
                    }
                };
                let haste = match p.get("AddKWs").map(|s| s.as_str()) {
                    None => false,
                    Some("Haste") => true,
                    Some(k) => {
                        fail(format!("GainControl keywords {k}"));
                        return None;
                    }
                };
                tgt = self.add_target(&p)?;
                out.push(Effect::GainControl {
                    what: self.obj(&p, tgt)?,
                    until_eot,
                    untap: p.get("Untap").map(|s| s == "True").unwrap_or(false),
                    haste,
                });
            }
            "DelayedTrigger" => {
                allow!(
                    "Mode",
                    "Phase",
                    "ValidPlayer",
                    "ThisTurn",
                    "NextTurn",
                    "Execute",
                    "RememberObjects",
                    "TriggerDescription"
                );
                if p.get("Mode").map(|s| s != "Phase").unwrap_or(true) {
                    fail(format!(
                        "delayed trigger mode {}",
                        p.get("Mode").cloned().unwrap_or_default()
                    ));
                    return None;
                }
                let step = match p.get("Phase").map(|s| s.as_str()) {
                    Some("End of Turn") => "end",
                    Some("EndCombat") => "end_combat",
                    Some("Upkeep") => "upkeep",
                    other => {
                        fail(format!("delayed trigger phase {}", other.unwrap_or("")));
                        return None;
                    }
                };
                let controller_turn = match p.get("ValidPlayer").map(|s| s.as_str()) {
                    None | Some("Player") => false,
                    Some("You") => true,
                    Some(v) => {
                        fail(format!("delayed trigger player {v}"));
                        return None;
                    }
                };
                let this_turn = p.get("ThisTurn").map(|s| s == "True").unwrap_or(false);
                // "Next upkeep" is always a later turn; end steps default to this turn.
                let next_turn = p.get("NextTurn").map(|s| s == "True").unwrap_or(false)
                    || (step == "upkeep" && !this_turn);
                let remember = match p.get("RememberObjects").map(|s| s.as_str()) {
                    None => None,
                    Some("Targeted") => {
                        Some(ObjRef::Target(self.targets.len().checked_sub(1)? as u8))
                    }
                    Some("Remembered") | Some("RememberedLKI") if self.remembered => {
                        Some(ObjRef::Previous)
                    }
                    Some("Self") => Some(ObjRef::This),
                    Some(r) => {
                        fail(format!("delayed trigger remembers {r}"));
                        return None;
                    }
                };
                let body = self.face.svars.get(p.get("Execute")?)?.clone();
                let mut t2 = Tx {
                    face: self.face,
                    targets: vec![],
                    notes: vec![],
                    multi: 0,
                    multi_min: 0,
                    multi_x: false,
                    parent_target: None,
                    roll_svar: None,
                    approx: false,
                    remembered: remember.is_some(),
                    iter_player: false,
                    self_trigger: false,
                    cast_trigger: false,
                    chosen_zone: None,
                    block_trigger: false,
                    blocker_self: false,
                    peeked_one: false,
                    remembered_target: false,
                };
                let effects = t2.effects(&body, depth + 1)?;
                if !t2.targets.is_empty() {
                    fail("delayed trigger with its own targets");
                    return None;
                }
                self.notes.extend(t2.notes);
                out.push(Effect::Delayed {
                    step: step.to_string(),
                    next_turn,
                    controller_turn,
                    remember,
                    effects,
                });
            }
            "Fight" => {
                allow!();
                // The defined fighter (often the parent's target) is resolved before this
                // ability's own target is added.
                let a = self.obj(&p, None)?;
                tgt = self.add_target(&p)?;
                let b = match tgt {
                    Some(t) => ObjRef::Target(t),
                    None => {
                        fail("fight without a target");
                        return None;
                    }
                };
                out.push(Effect::Fight { a, b });
            }
            "Attach" => {
                allow!("Object");
                let what = match p.get("Object").map(|s| s.as_str()) {
                    None | Some("Self") => ObjRef::This,
                    Some("Targeted") | Some("ParentTarget") => {
                        ObjRef::Target(self.targets.len().checked_sub(1)? as u8)
                    }
                    Some(o) => {
                        fail(format!("attach object {o}"));
                        return None;
                    }
                };
                tgt = self.add_target(&p)?;
                let to = self.obj(&p, tgt)?;
                out.push(Effect::Attach { what, to });
            }
            "DigUntil" => {
                allow!(
                    "Valid",
                    "FoundDestination",
                    "RevealedDestination",
                    "RevealedLibraryPosition",
                    "RevealRandomOrder",
                    "RememberFound",
                    "ValidDescription"
                );
                if p.get("Amount").is_some() {
                    fail("DigUntil amount");
                    return None;
                }
                let found_to = match p
                    .get("FoundDestination")
                    .map(|s| s.as_str())
                    .unwrap_or("Hand")
                {
                    "Hand" => "hand",
                    "Battlefield" => "battlefield",
                    "Graveyard" => "graveyard",
                    d => {
                        fail(format!("DigUntil found to {d}"));
                        return None;
                    }
                };
                let rest_to = match (
                    p.get("RevealedDestination")
                        .map(|s| s.as_str())
                        .unwrap_or("Graveyard"),
                    p.get("RevealedLibraryPosition").map(|s| s.as_str()),
                ) {
                    ("Library", Some("-1")) | ("Library", None) => "bottom",
                    ("Graveyard", _) => "graveyard",
                    ("Exile", _) => "exile",
                    (d, _) => {
                        fail(format!("DigUntil rest to {d}"));
                        return None;
                    }
                };
                out.push(Effect::DigUntil {
                    filter: valid(p.get("Valid").map(|s| s.as_str()).unwrap_or("Card"))?,
                    found_to: found_to.into(),
                    rest_to: rest_to.into(),
                });
            }
            "ImmediateTrigger" => {
                // Reflexive trigger ("when you do, ..."): its effects follow directly; its targets
                // are chosen with the parent's (slightly earlier than the rules say).
                allow!("Execute", "RememberObjects", "TriggerDescription");
                if p.get("RememberObjects")
                    .map(|r| !(r == "Remembered" && self.remembered) && r != "Targeted")
                    .unwrap_or(false)
                {
                    fail("reflexive trigger remembers other objects");
                    return None;
                }
                let body = self.face.svars.get(p.get("Execute")?)?.clone();
                let had = self.targets.len();
                out.extend(self.effects(&body, depth + 1)?);
                if self.targets.len() > had {
                    self.notes.push(
                        "a reflexive trigger's targets are chosen with the parent ability".into(),
                    );
                }
            }
            "RepeatEach" if p.contains_key("RepeatPlayers") => {
                allow!(
                    "RepeatPlayers",
                    "RepeatSubAbility",
                    "StartingWith",
                    "ClearRememberedBeforeLoop",
                    "ChangeZoneTable",
                    "DamageMap"
                );
                let who = match p.get("RepeatPlayers")?.as_str() {
                    "Player" => PlayerRef::EachPlayer,
                    "Player.Opponent" | "Opponent" => PlayerRef::EachOpponent,
                    o => {
                        fail(format!("repeat for players {o}"));
                        return None;
                    }
                };
                let body = self.face.svars.get(p.get("RepeatSubAbility")?)?.clone();
                let before = self.iter_player;
                self.iter_player = true;
                let effects = self.effects(&body, depth + 1);
                self.iter_player = before;
                out.push(Effect::ForEachPlayer {
                    who,
                    effects: effects?,
                });
            }
            "Investigate" => {
                allow!("Num");
                out.push(Effect::CreateToken {
                    token: token_spec("c_a_clue_draw")?,
                    n: self.amount(p.get("Num"), 1)?,
                    tapped: false,
                    pt: None,
                });
            }
            "PreventDamage" => {
                allow!("Amount");
                tgt = self.add_target(&p)?;
                let Some(t) = tgt else {
                    fail("PreventDamage without a target");
                    return None;
                };
                let n: u32 = match p.get("Amount").map(|s| s.parse()) {
                    None => 1,
                    Some(Ok(n)) => n,
                    Some(Err(_)) => {
                        fail("PreventDamage variable amount");
                        return None;
                    }
                };
                out.push(Effect::PreventNext { target: t, n });
            }
            "TargetOnly" => {
                // Only chooses targets; the sub-abilities act on them ("Defined$ Targeted").
                allow!();
                if self.add_target(&p)?.is_none() {
                    fail("TargetOnly without targets");
                    return None;
                }
            }
            "RemoveCounter" => {
                allow!("CounterType", "CounterNum");
                let n: i32 = match p.get("CounterNum").map(|s| s.parse::<i32>()) {
                    None => 1,
                    Some(Ok(n)) => n,
                    Some(Err(_)) => {
                        fail("RemoveCounter variable or all");
                        return None;
                    }
                };
                let ct = p.get("CounterType")?;
                if ct == "Any" || ct == "All" {
                    fail("RemoveCounter of any kind");
                    return None;
                }
                tgt = self.add_target(&p)?;
                out.push(Effect::AddNamedCounters {
                    what: self.obj(&p, tgt)?,
                    counter: ct.to_lowercase(),
                    n: Amount::N(-n),
                });
            }
            "Proliferate" => {
                allow!("Amount");
                let n: u32 = match p.get("Amount") {
                    None => 1,
                    Some(a) => match a.parse() {
                        Ok(n) if n <= 5 => n,
                        _ => {
                            fail("proliferate amount");
                            return None;
                        }
                    },
                };
                for _ in 0..n {
                    out.push(Effect::Proliferate);
                }
            }
            "Regenerate" => {
                allow!();
                tgt = self.add_target(&p)?;
                out.push(Effect::Regenerate {
                    what: self.obj(&p, tgt)?,
                });
            }
            "Animate" | "AnimateAll" => {
                allow!(
                    "ValidCards",
                    "Power",
                    "Toughness",
                    "Types",
                    "Keywords",
                    "Duration",
                    "Colors",
                    "OverwriteColors",
                    "RemoveCreatureTypes",
                    "AddAllCreatureTypes",
                    "Triggers",
                    "sVars"
                );
                let what = if api == "AnimateAll" {
                    ObjRef::Each(valid(p.get("ValidCards")?)?)
                } else {
                    tgt = self.add_target(&p)?;
                    self.obj(&p, tgt)?
                };
                let num = |k: &str| -> Option<Option<i32>> {
                    match p.get(k) {
                        None => Some(None),
                        Some(v) => match v.parse() {
                            Ok(n) => Some(Some(n)),
                            Err(_) => {
                                fail(format!("Animate {k} {v}"));
                                None
                            }
                        },
                    }
                };
                let (power, toughness) = (num("Power")?, num("Toughness")?);
                let mut types = vec![];
                let mut subtypes = vec![];
                if let Some(ts) = p.get("Types") {
                    for t in ts.split(',') {
                        let t = t.trim();
                        match ctype(t) {
                            Some(Some(ct)) => types.push(ct),
                            _ if is_subtype(t) => subtypes.push(t.to_string()),
                            _ => {
                                fail(format!("Animate type {t}"));
                                return None;
                            }
                        }
                    }
                }
                let mut keywords = vec![];
                if p.get("AddAllCreatureTypes")
                    .map(|s| s == "True")
                    .unwrap_or(false)
                {
                    keywords.push(Keyword::Changeling);
                }
                if let Some(k) = p.get("Keywords") {
                    for w in k.split(" & ") {
                        match Keyword::parse(w) {
                            Some(kw) => keywords.push(kw),
                            None => {
                                fail(format!(
                                    "Animate keyword {}",
                                    w.split(':').next().unwrap_or(w)
                                ));
                                return None;
                            }
                        }
                    }
                }
                let colors = match p.get("Colors") {
                    None => None,
                    Some(cs) => {
                        let mut c = mtg_cards::Colors::NONE;
                        for w in cs.split(',') {
                            match w.trim() {
                                "White" => c.insert(mtg_cards::Color::W),
                                "Blue" => c.insert(mtg_cards::Color::U),
                                "Black" => c.insert(mtg_cards::Color::B),
                                "Red" => c.insert(mtg_cards::Color::R),
                                "Green" => c.insert(mtg_cards::Color::G),
                                "Colorless" => {}
                                o => {
                                    fail(format!("Animate color {o}"));
                                    return None;
                                }
                            }
                        }
                        Some(c)
                    }
                };
                let until_eot = match p.get("Duration").map(|s| s.as_str()) {
                    None => true,
                    Some("Permanent") => false,
                    Some(d) => {
                        fail(format!("Animate duration {d}"));
                        return None;
                    }
                };
                if let Some(tn) = p.get("Triggers") {
                    let mut statics = vec![];
                    for name in tn.split(',') {
                        let t = translate_trigger_svar(self.face, name.trim())?;
                        statics.push(StaticDef::GrantTrigger {
                            scope: crate::behavior::BuffScope::Matching(Selector {
                                remembered: true,
                                ..Default::default()
                            }),
                            trigger: Box::new(t),
                        });
                    }
                    if matches!(what, ObjRef::Each(_)) {
                        fail("Animate all with granted triggers");
                        return None;
                    }
                    out.push(Effect::TempStatic {
                        statics,
                        remember: Some(what.clone()),
                        until_eot,
                        until_next_turn: false,
                    });
                }
                out.push(Effect::Animate {
                    what,
                    power,
                    toughness,
                    types,
                    subtypes,
                    replace_subtypes: p
                        .get("RemoveCreatureTypes")
                        .map(|s| s == "True")
                        .unwrap_or(false),
                    keywords,
                    colors,
                    until_eot,
                });
            }
            "Pump" | "PumpAll" => {
                allow!("NumAtt", "NumDef", "KW", "ValidCards", "Duration");
                let num = |k: &str| -> Option<i32> {
                    p.get(k)
                        .map(|s| s.trim_start_matches('+').parse().ok())
                        .unwrap_or(Some(0))
                };
                let mut kws = vec![];
                let mut skip_untap = false;
                if let Some(k) = p.get("KW") {
                    for w in k.split(" & ") {
                        if matches!(
                            w.trim(),
                            "Protection from each color" | "Protection from all colors"
                        ) {
                            for c in mtg_cards::Color::ALL {
                                kws.push(Keyword::protection_from(c));
                            }
                            continue;
                        }
                        if matches!(
                            w.trim(),
                            "HIDDEN This card doesn't untap during your next untap step."
                                | "HIDDEN CARDNAME doesn't untap during your next untap step."
                        ) {
                            skip_untap = true;
                            continue;
                        }
                        let w = match w.trim() {
                            "HIDDEN CARDNAME can't block." => "cantblock_marker",
                            "HIDDEN Unblockable" | "HIDDEN CARDNAME can't be blocked." => {
                                "cantbeblocked_marker"
                            }
                            x => x,
                        };
                        if w == "cantblock_marker" {
                            kws.push(Keyword::CantBlock);
                            continue;
                        }
                        if w == "cantbeblocked_marker" {
                            kws.push(Keyword::CantBeBlocked);
                            continue;
                        }
                        match Keyword::parse(w) {
                            Some(kw) => kws.push(kw),
                            None => {
                                fail(format!("pump keyword {}", w.split(':').next().unwrap_or(w)));
                                return None;
                            }
                        }
                    }
                }
                let what = if api == "PumpAll" {
                    ObjRef::Each(valid(p.get("ValidCards")?)?)
                } else {
                    tgt = self.add_target(&p)?;
                    self.obj(&p, tgt)?
                };
                if skip_untap {
                    out.push(Effect::SkipNextUntap { what: what.clone() });
                }
                if let Some(d) = p.get("Duration") {
                    let until_next_turn = match d.as_str() {
                        "Permanent" => false,
                        "UntilYourNextTurn" => true,
                        _ => {
                            fail(format!("pump duration {d}"));
                            return None;
                        }
                    };
                    let (Some(pw), Some(tg)) = (num("NumAtt"), num("NumDef")) else {
                        fail("pump duration with variable amounts");
                        return None;
                    };
                    let mut ks = KeywordSet::default();
                    for k in &kws {
                        ks.insert(*k);
                    }
                    let buff = StaticDef::Buff {
                        scope: crate::behavior::BuffScope::Matching(Selector {
                            remembered: true,
                            ..Default::default()
                        }),
                        power: Amount::N(pw),
                        toughness: Amount::N(tg),
                        negate: (false, false),
                        keywords: ks,
                    };
                    let (statics, remember) = match &what {
                        ObjRef::Each(sel) => (
                            vec![StaticDef::Buff {
                                scope: crate::behavior::BuffScope::Matching(sel.clone()),
                                power: Amount::N(pw),
                                toughness: Amount::N(tg),
                                negate: (false, false),
                                keywords: ks,
                            }],
                            None,
                        ),
                        w => (vec![buff], Some(w.clone())),
                    };
                    out.push(Effect::TempStatic {
                        statics,
                        remember,
                        until_eot: false,
                        until_next_turn,
                    });
                    // Skip the plain until-end-of-turn pump below.
                    if let Some(sub) = p.get("SubAbility") {
                        let body = self.face.svars.get(sub)?.clone();
                        out.extend(self.effects(&body, depth + 1)?);
                    }
                    return Some(out);
                }
                match (num("NumAtt"), num("NumDef")) {
                    (Some(pw), Some(tg)) => out.push(Effect::Pump {
                        what,
                        power: pw,
                        toughness: tg,
                        keywords: kws,
                    }),
                    _ => {
                        // Variable amounts: "+X", "-X" with X defined by an SVar.
                        let var = |k: &str| -> Option<(Amount, bool)> {
                            match p.get(k) {
                                None => Some((Amount::N(0), false)),
                                Some(v) if v == "Double" => {
                                    let ObjRef::Target(i) = what else {
                                        fail("amount Double");
                                        return None;
                                    };
                                    Some((
                                        if k == "NumAtt" {
                                            Amount::TargetPower(i)
                                        } else {
                                            Amount::TargetToughness(i)
                                        },
                                        false,
                                    ))
                                }
                                Some(v) => {
                                    let neg = v.starts_with('-');
                                    let name = v.trim_start_matches(['+', '-']).to_string();
                                    Some((self.amount(Some(&name), 0)?, neg))
                                }
                            }
                        };
                        let (pa, pn) = var("NumAtt")?;
                        let (ta, tn) = var("NumDef")?;
                        out.push(Effect::PumpBy {
                            what,
                            power: pa,
                            toughness: ta,
                            negate: (pn, tn),
                            keywords: kws,
                        });
                    }
                }
            }
            "Token" => {
                allow!(
                    "TokenScript",
                    "TokenAmount",
                    "TokenTapped",
                    "AtEOT",
                    "PumpKeywords",
                    "PumpDuration",
                    "TokenPower",
                    "TokenToughness"
                );
                let n = self.amount(p.get("TokenAmount"), 1)?;
                let tp = match p.get("TokenPower") {
                    Some(_) => Some(self.amount(p.get("TokenPower"), 0)?),
                    None => None,
                };
                let tt = match p.get("TokenToughness") {
                    Some(_) => Some(self.amount(p.get("TokenToughness"), 0)?),
                    None => None,
                };
                for script in p.get("TokenScript")?.split(',') {
                    let spec = token_spec(script)?;
                    let pt = if tp.is_none() && tt.is_none() {
                        None
                    } else {
                        let pw = tp.clone().or(spec.power.map(Amount::N));
                        let tg = tt.clone().or(spec.toughness.map(Amount::N));
                        match (pw, tg) {
                            (Some(a), Some(b)) => Some((a, b)),
                            _ => {
                                fail("param TokenPower");
                                return None;
                            }
                        }
                    };
                    out.push(Effect::CreateToken {
                        token: spec,
                        n: n.clone(),
                        tapped: p.get("TokenTapped").map(|s| s == "True").unwrap_or(false),
                        pt,
                    });
                    // "It gains haste. Exile/sacrifice it at the beginning of the next end step."
                    match p.get("PumpKeywords").map(|s| s.as_str()) {
                        None => {}
                        Some("Haste") => out.push(Effect::Pump {
                            what: ObjRef::Previous,
                            power: 0,
                            toughness: 0,
                            keywords: vec![Keyword::Haste],
                        }),
                        Some(k) => {
                            fail(format!("token pump keywords {k}"));
                            return None;
                        }
                    }
                    match p.get("AtEOT").map(|s| s.as_str()) {
                        None => {}
                        Some("Exile") => out.push(Effect::AtEndStep {
                            what: ObjRef::Previous,
                            exile: true,
                        }),
                        Some("Sacrifice") => out.push(Effect::AtEndStep {
                            what: ObjRef::Previous,
                            exile: false,
                        }),
                        Some(o) => {
                            fail(format!("token AtEOT {o}"));
                            return None;
                        }
                    }
                }
            }
            "ChangeZone" => {
                allow!(
                    "Origin",
                    "Destination",
                    "ChangeType",
                    "ChangeNum",
                    "Tapped",
                    "Shuffle",
                    "Hidden",
                    "Reorder",
                    "LibraryPosition",
                    "DefinedPlayer",
                    "ShuffleNonMandatory",
                    "GainControl",
                    "Duration",
                    "Chooser",
                    "AlreadyRevealed",
                    "Mandatory",
                    "OriginAlternative",
                    "AlternativeMessage",
                    "ShowCardToActivator",
                    "AtEOT"
                );
                match p.get("Duration").map(|s| s.as_str()) {
                    None => {}
                    Some("UntilHostLeavesPlay")
                        if p.get("Origin").map(|s| s == "Battlefield").unwrap_or(false)
                            && p.get("Destination").map(|s| s == "Exile").unwrap_or(false)
                            && !p.contains_key("ChangeType") =>
                    {
                        if p.keys().any(|k| {
                            k.starts_with("Condition")
                                || k == "IsPresent"
                                || k == "CheckSVar"
                                || k == "UnlessCost"
                        }) {
                            fail("conditional exile until leaves");
                            return None;
                        }
                        tgt = self.add_target(&p)?;
                        let what = self.obj(&p, tgt)?;
                        out.push(Effect::ExileLinked { what });
                        if let Some(sub) = p.get("SubAbility") {
                            let body = self.face.svars.get(sub)?.clone();
                            self.remembered = p.contains_key("RememberChanged");
                            out.extend(self.effects(&body, depth + 1)?);
                        }
                        return Some(out);
                    }
                    Some(d) => {
                        fail(format!("ChangeZone duration {d}"));
                        return None;
                    }
                }
                let origin = match p.get("Origin") {
                    Some(o) => o.as_str(),
                    // A defined object moves from wherever it is.
                    None if p.contains_key("Defined") => "Any",
                    None => {
                        fail("ChangeZone without origin");
                        return None;
                    }
                };
                let dest = p.get("Destination")?.as_str();
                if p.contains_key("OriginAlternative")
                    && (origin != "Library"
                        || !p.contains_key("ChangeType")
                        || p.contains_key("Chooser")
                        || (dest == "Library" && p.contains_key("RememberChanged")))
                {
                    fail("param OriginAlternative");
                    return None;
                }
                if let (Some(ch), Some(dp)) = (p.get("Chooser"), p.get("DefinedPlayer")) {
                    // "Look at target opponent's hand and exile a nonland card from it."
                    if !matches!(origin, "Hand" | "Graveyard" | "Library")
                        || !matches!(
                            dest,
                            "Exile" | "Hand" | "Graveyard" | "Battlefield" | "Library"
                        )
                        || p.keys().any(|k| {
                            k.starts_with("Condition")
                                || k == "IsPresent"
                                || k == "CheckSVar"
                                || k == "UnlessCost"
                                || k == "Optional"
                        })
                    {
                        fail(format!("ChangeZone chosen {origin}->{dest}"));
                        return None;
                    }
                    if p.contains_key("ValidTgts") {
                        tgt = self.add_target(&p)?;
                        let _ = tgt;
                    }
                    let they_choose = match ch.as_str() {
                        "You" => false,
                        "Targeted" | "TargetedPlayer" => true,
                        c => {
                            fail(format!("ChangeZone chooser {c}"));
                            return None;
                        }
                    };
                    let who = match dp.as_str() {
                        "Targeted" | "TargetedPlayer" => {
                            PlayerRef::Target(self.targets.len().checked_sub(1)? as u8)
                        }
                        "You" => PlayerRef::You,
                        "Player" => PlayerRef::EachPlayer,
                        "Opponent" | "Player.Opponent" => PlayerRef::EachOpponent,
                        d => {
                            fail(format!("ChangeZone chosen from {d}"));
                            return None;
                        }
                    };
                    let ct = p
                        .get("ChangeType")
                        .map(|s| {
                            s.replace("+TargetedPlayerCtrl", "")
                                .replace(".TargetedPlayerCtrl", "")
                        })
                        .unwrap_or_else(|| "Card".into());
                    let linked = match p.get("Duration").map(|s| s.as_str()) {
                        None => false,
                        Some("UntilHostLeavesPlay") if dest == "Exile" => true,
                        Some(d) => {
                            fail(format!("ChangeZone duration {d}"));
                            return None;
                        }
                    };
                    let n = match p.get("ChangeNum").map(|s| s.as_str()) {
                        None => Amount::N(1),
                        Some(x) => self.amount(Some(&x.to_string()), 1)?,
                    };
                    if !they_choose {
                        self.notes
                            .push("the card is chosen by a fixed rule: highest mana value".into());
                    } else {
                        self.notes.push(
                            "the other player's choice uses a fixed rule: lowest mana value".into(),
                        );
                    }
                    out.push(Effect::TakeFromZone {
                        who,
                        from: origin.to_lowercase(),
                        filter: valid(&ct)?,
                        n,
                        to: dest.to_lowercase(),
                        they_choose,
                        linked,
                    });
                    if let Some(sub) = p.get("SubAbility") {
                        let body = self.face.svars.get(sub)?.clone();
                        self.remembered = p.contains_key("RememberChanged");
                        out.extend(self.effects(&body, depth + 1)?);
                    }
                    return Some(out);
                }
                if origin == "Battlefield"
                    && dest == "Hand"
                    && p.contains_key("ChangeType")
                    && !p.contains_key("ValidTgts")
                {
                    // "Return a land you control to its owner's hand" (you choose).
                    let filter = valid(p.get("ChangeType")?)?;
                    if filter.controller != Some(Who::You) {
                        fail("ChangeZone hidden bounce of non-own permanents");
                        return None;
                    }
                    out.push(Effect::ReturnChosen {
                        filter,
                        n: p.get("ChangeNum")
                            .map(|s| s.parse().ok())
                            .unwrap_or(Some(1))?,
                    });
                } else if origin == "Library"
                    && dest == "Library"
                    && p.contains_key("RememberChanged")
                    && p.contains_key("ChangeType")
                {
                    // Cultivate pattern: find N cards, then put remembered ones onto the battlefield
                    // and the rest into the hand. Translated as two searches of the same filter.
                    let filter = valid(p.get("ChangeType")?)?;
                    let n: u32 = p
                        .get("ChangeNum")
                        .map(|s| s.parse().ok())
                        .unwrap_or(Some(1))?;
                    let mut sub = p.get("SubAbility").cloned();
                    let mut placed = 0u32;
                    let mut rest_to: Option<SearchDest> = None;
                    let mut guard = 0;
                    while let Some(name) = sub.clone() {
                        guard += 1;
                        if guard > 6 {
                            break;
                        }
                        let sp = params(self.face.svars.get(&name)?);
                        let api = sp.get("DB").map(|s| s.as_str()).unwrap_or("");
                        if api == "Cleanup" {
                            sub = sp.get("SubAbility").cloned();
                            continue;
                        }
                        if api != "ChangeZone"
                            || sp.get("Origin").map(|s| s.as_str()) != Some("Library")
                            || !sp
                                .get("ChangeType")
                                .map(|s| s.contains("IsRemembered"))
                                .unwrap_or(false)
                        {
                            fail("ChangeZone remembered library pattern");
                            return None;
                        }
                        let k: Option<u32> = sp.get("ChangeNum").and_then(|s| s.parse().ok());
                        let to = match sp.get("Destination").map(|s| s.as_str()) {
                            Some("Battlefield") => SearchDest::Battlefield {
                                tapped: sp.get("Tapped").map(|s| s == "True").unwrap_or(false),
                            },
                            Some("Hand") => SearchDest::Hand,
                            _ => {
                                fail("ChangeZone remembered library pattern");
                                return None;
                            }
                        };
                        match k {
                            Some(k) if placed + k < n => {
                                out.push(Effect::Search {
                                    filter: filter.clone(),
                                    n: k,
                                    to,
                                    who: PlayerRef::You,
                                });
                                placed += k;
                            }
                            _ => rest_to = Some(to),
                        }
                        sub = sp.get("SubAbility").cloned();
                    }
                    let Some(rest) = rest_to else {
                        fail("ChangeZone remembered library pattern");
                        return None;
                    };
                    if n > placed {
                        out.push(Effect::Search {
                            filter,
                            n: n - placed,
                            to: rest,
                            who: PlayerRef::You,
                        });
                    }
                    self.notes.push(
                        "the found cards are split by two searches with the same filter".into(),
                    );
                    return Some(out);
                } else if origin == "Library" && p.contains_key("ChangeType") {
                    if p.contains_key("ValidTgts") {
                        tgt = self.add_target(&p)?;
                        let _ = tgt;
                    }
                    let filter = valid(p.get("ChangeType")?)?;
                    let n_amt = self.amount(p.get("ChangeNum"), 1)?;
                    let n_fixed: Option<u32> = match &n_amt {
                        Amount::N(k) if *k >= 0 => Some(*k as u32),
                        _ => None,
                    };
                    let tapped = p.get("Tapped").map(|s| s == "True").unwrap_or(false);
                    let lpos = p.get("LibraryPosition").map(|s| s.as_str());
                    let mut also: Vec<String> = vec![];
                    if let Some(alt) = p.get("OriginAlternative") {
                        for z in alt.split(',') {
                            match z.trim() {
                                "Graveyard" => also.push("graveyard".into()),
                                "Hand" => also.push("hand".into()),
                                z => {
                                    fail(format!("search also in {z}"));
                                    return None;
                                }
                            }
                        }
                    }
                    let simple = match (dest, lpos, n_fixed) {
                        _ if !also.is_empty() => None,
                        ("Hand", None, Some(_)) => Some(SearchDest::Hand),
                        ("Battlefield", None, Some(_)) => Some(SearchDest::Battlefield { tapped }),
                        ("Library", Some("0"), Some(1)) => Some(SearchDest::LibraryTop),
                        _ => None,
                    };
                    let to_s = match (dest, lpos) {
                        ("Hand", None) => "hand".to_string(),
                        ("Battlefield", None) => "battlefield".to_string(),
                        ("Graveyard", None) => "graveyard".to_string(),
                        ("Exile", None) => "exile".to_string(),
                        ("Library", Some("0")) | ("Library", None) => "library:0".to_string(),
                        ("Library", Some("-1")) => "library:-1".to_string(),
                        _ => {
                            fail(format!("search destination {dest}"));
                            return None;
                        }
                    };
                    if p.contains_key("ExileFaceDown") {
                        self.notes
                            .push("cards exiled face down are exiled face up".into());
                    }
                    let who = match p.get("DefinedPlayer").map(|s| s.as_str()) {
                        None | Some("You") => PlayerRef::You,
                        Some("TargetedController") | Some("TargetedPlayer") | Some("Targeted") => {
                            PlayerRef::Target(self.targets.len().checked_sub(1)? as u8)
                        }
                        Some("TriggeredPlayer") | Some("TriggeredCardController") => {
                            PlayerRef::EventPlayer
                        }
                        Some(d) => {
                            fail(format!("search DefinedPlayer {d}"));
                            return None;
                        }
                    };
                    if who != PlayerRef::You {
                        self.notes.push(
                            "'its controller may search': the search is always performed".into(),
                        );
                    }
                    let mandatory = p.get("Mandatory").map(|s| s == "True").unwrap_or(false);
                    match simple {
                        Some(to) if !mandatory => out.push(Effect::Search {
                            filter,
                            n: n_fixed?,
                            to,
                            who,
                        }),
                        _ => {
                            if to_s == "library:0" && n_fixed != Some(1) {
                                self.notes.push(
                                    "cards put on top of the library keep their order (not chosen)"
                                        .into(),
                                );
                            }
                            out.push(Effect::SearchEx {
                                who,
                                filter,
                                n: Some(n_amt),
                                to: to_s,
                                tapped,
                                mandatory,
                                also,
                            })
                        }
                    }
                } else if p.contains_key("ValidTgts") && !p.contains_key("ChangeType") {
                    // Library destination: shuffled in, or at a position (0 = top).
                    let lib_to: Option<String> =
                        if p.get("Shuffle").map(|s| s == "True").unwrap_or(false) {
                            Some("library_shuffle".into())
                        } else {
                            match p
                                .get("LibraryPosition")
                                .map(|s| s.parse::<i32>().ok())
                                .unwrap_or(Some(0))
                            {
                                Some(k) if k >= -1 => Some(format!("library:{k}")),
                                _ => {
                                    if dest == "Library" {
                                        fail("library position");
                                    }
                                    None
                                }
                            }
                        };
                    match (origin, dest) {
                        ("Battlefield", "Exile") => {
                            tgt = self.add_target(&p)?;
                            out.push(Effect::Exile {
                                what: self.obj(&p, tgt)?,
                            });
                        }
                        ("Battlefield", "Hand") => {
                            tgt = self.add_target(&p)?;
                            out.push(Effect::Bounce {
                                what: self.obj(&p, tgt)?,
                            });
                        }
                        ("Graveyard", "Hand")
                        | ("Graveyard", "Battlefield")
                        | ("Graveyard", "Library") => {
                            let mut q = p.clone();
                            q.insert("TgtZone".into(), "Graveyard".into());
                            let t = self.add_target(&q)??;
                            let tapped = p.get("Tapped").map(|s| s == "True").unwrap_or(false);
                            let gain = p.get("GainControl").map(|s| s == "True").unwrap_or(false);
                            let own = self.targets[t as usize].filter.controller == Some(Who::You);
                            match dest {
                                "Hand" => out.push(Effect::ReturnFromGraveyard {
                                    target: t,
                                    to: SearchDest::Hand,
                                }),
                                "Battlefield" if !tapped && (gain || own) => {
                                    out.push(Effect::ReturnFromGraveyard {
                                        target: t,
                                        to: SearchDest::Battlefield { tapped: false },
                                    })
                                }
                                "Battlefield" => out.push(Effect::MoveTo {
                                    what: ObjRef::Target(t),
                                    to: if gain {
                                        "battlefield_you".into()
                                    } else {
                                        "battlefield".into()
                                    },
                                    tapped,
                                }),
                                _ => out.push(Effect::MoveTo {
                                    what: ObjRef::Target(t),
                                    to: lib_to.clone()?,
                                    tapped: false,
                                }),
                            }
                            // "Return it ... sacrifice/exile it at the beginning of the next
                            // end step."
                            match (dest, p.get("AtEOT").map(|s| s.as_str())) {
                                (_, None) => {}
                                ("Battlefield", Some(w @ ("Sacrifice" | "Exile"))) => {
                                    out.push(Effect::AtEndStep {
                                        what: ObjRef::Previous,
                                        exile: w == "Exile",
                                    });
                                }
                                (_, Some(o)) => {
                                    fail(format!("ChangeZone AtEOT {o}"));
                                    return None;
                                }
                            }
                        }
                        ("Battlefield", "Library") => {
                            let t = self.add_target(&p)??;
                            match lib_to.clone()?.as_str() {
                                "library:0" | "library:-1" => out.push(Effect::PutOnLibrary {
                                    what: ObjRef::Target(t),
                                    top: lib_to.as_deref() == Some("library:0"),
                                }),
                                to => out.push(Effect::MoveTo {
                                    what: ObjRef::Target(t),
                                    to: to.to_string(),
                                    tapped: false,
                                }),
                            }
                        }
                        ("Battlefield", "Graveyard") => {
                            let t = self.add_target(&p)??;
                            out.push(Effect::MoveTo {
                                what: ObjRef::Target(t),
                                to: "graveyard".into(),
                                tapped: false,
                            });
                        }
                        ("Graveyard", "Exile") => {
                            let mut q = p.clone();
                            q.insert("TgtZone".into(), "Graveyard".into());
                            let t = self.add_target(&q)??;
                            out.push(Effect::Exile {
                                what: ObjRef::Target(t),
                            });
                        }
                        ("Stack", "Hand" | "Exile" | "Library" | "Graveyard")
                            if p.get("TargetType").map(|s| s == "Spell").unwrap_or(false) =>
                        {
                            let t = self.add_target(&p)??;
                            let to = match dest {
                                "Hand" => "hand".to_string(),
                                "Exile" => "exile".to_string(),
                                "Graveyard" => "graveyard".to_string(),
                                _ => lib_to.clone()?,
                            };
                            out.push(Effect::MoveTo {
                                what: ObjRef::Target(t),
                                to,
                                tapped: false,
                            });
                        }
                        (o, d) => {
                            fail(format!("ChangeZone targeted {o}->{d}"));
                            return None;
                        }
                    }
                } else if origin == "Hand"
                    && dest == "Library"
                    && !p.contains_key("ValidTgts")
                    && !p.contains_key("ChangeType")
                    && p.get("Defined").is_none()
                {
                    // Brainstorm-style: put N cards from your hand on top.
                    out.push(Effect::PutFromHandOnTop {
                        n: p.get("ChangeNum")
                            .map(|s| s.parse().ok())
                            .unwrap_or(Some(1))?,
                    });
                } else if origin == "Hand"
                    && dest == "Battlefield"
                    && p.get("ChangeType").map(|s| s == "Land").unwrap_or(false)
                {
                    out.push(Effect::PutLandFromHand {
                        tapped: p.get("Tapped").map(|s| s == "True").unwrap_or(false),
                    });
                } else if !p.contains_key("ValidTgts")
                    && p.contains_key("ChangeType")
                    && (origin == "Hand" || origin == "Graveyard")
                    && matches!(dest, "Battlefield" | "Hand")
                    && p.get("DefinedPlayer").is_none()
                {
                    let mut filter = valid(p.get("ChangeType")?)?;
                    filter.controller = None; // own hand/graveyard
                    let n: u32 = match p.get("ChangeNum").map(|s| s.as_str()) {
                        None => 1,
                        Some(x) => match x.parse() {
                            Ok(n) => n,
                            Err(_) => {
                                fail("ChangeZone variable number");
                                return None;
                            }
                        },
                    };
                    let to = if dest == "Hand" {
                        SearchDest::Hand
                    } else {
                        SearchDest::Battlefield {
                            tapped: p.get("Tapped").map(|s| s == "True").unwrap_or(false),
                        }
                    };
                    out.push(Effect::MoveChosen {
                        zone: origin.to_lowercase(),
                        filter,
                        n,
                        to,
                    });
                    self.notes.push(
                        "the card(s) are chosen by a fixed rule: highest mana value first".into(),
                    );
                } else if !p.contains_key("ValidTgts")
                    && !p.contains_key("ChangeType")
                    && (p.contains_key("Defined")
                        || origin == "Graveyard"
                        || origin == "Exile"
                        || origin == "Battlefield")
                {
                    // Move a defined object: "return it to the battlefield", "exile CARDNAME".
                    let mut what = self.obj(&p, None)?;
                    if what == ObjRef::This && origin != "Battlefield" {
                        what = ObjRef::SelfCard;
                    }
                    if origin == "Stack" && matches!(what, ObjRef::SelfCard) {
                        fail("ChangeZone of the resolving spell itself");
                        return None;
                    }
                    let gain = p.get("GainControl").map(|s| s == "True").unwrap_or(false);
                    let tapped = p.get("Tapped").map(|s| s == "True").unwrap_or(false);
                    match dest {
                        "Battlefield" if gain => out.push(Effect::MoveTo {
                            what,
                            to: "battlefield_you".into(),
                            tapped,
                        }),
                        "Battlefield" => out.push(Effect::ReturnToBattlefield { what, tapped }),
                        "Exile" => out.push(Effect::Exile { what }),
                        "Hand" => out.push(Effect::Bounce { what }),
                        "Graveyard" => out.push(Effect::MoveTo {
                            what,
                            to: "graveyard".into(),
                            tapped: false,
                        }),
                        "Library" => {
                            let to = if p.get("Shuffle").map(|s| s == "True").unwrap_or(false) {
                                "library_shuffle".to_string()
                            } else {
                                let pos: i32 = p
                                    .get("LibraryPosition")
                                    .map(|s| s.parse().ok())
                                    .unwrap_or(Some(0))?;
                                if pos < -1 {
                                    fail("library position from the bottom");
                                    return None;
                                }
                                format!("library:{pos}")
                            };
                            out.push(Effect::MoveTo {
                                what,
                                to,
                                tapped: false,
                            });
                        }
                        d => {
                            fail(format!("ChangeZone defined to {d}"));
                            return None;
                        }
                    }
                } else {
                    fail(format!(
                        "ChangeZone {origin}->{dest}{}{}{}",
                        if p.contains_key("ValidTgts") {
                            " targeted"
                        } else {
                            ""
                        },
                        if p.contains_key("ChangeType") {
                            " typed"
                        } else {
                            ""
                        },
                        p.get("Defined")
                            .map(|d| format!(" defined {d}"))
                            .unwrap_or_default()
                    ));
                    return None;
                }
            }
            "ChangeZoneAll"
                if p.get("Origin").map(|s| s == "Graveyard").unwrap_or(false)
                    && p.get("Destination").map(|s| s == "Exile").unwrap_or(false)
                    && p.get("ChangeType").map(|s| s == "Card").unwrap_or(false) =>
            {
                allow!("Origin", "Destination", "ChangeType");
                tgt = self.add_target(&p)?;
                let who = match tgt {
                    Some(t) => PlayerRef::Target(t),
                    None => match p.get("Defined").map(|s| s.as_str()) {
                        None | Some("Player") => PlayerRef::EachPlayer,
                        Some("Player.Opponent") => PlayerRef::EachOpponent,
                        Some("You") => PlayerRef::You,
                        Some("TargetedPlayer") => {
                            PlayerRef::Target(self.targets.len().checked_sub(1)? as u8)
                        }
                        Some(d) => {
                            fail(format!("ExileGraveyard defined {d}"));
                            return None;
                        }
                    },
                };
                out.push(Effect::ExileGraveyard { who });
            }
            "ChangeZoneAll" if p.get("Origin").map(|s| s == "Graveyard").unwrap_or(false) => {
                allow!("Origin", "Destination", "ChangeType", "Shuffle");
                tgt = self.add_target(&p)?;
                let who = match tgt {
                    Some(t) => PlayerRef::Target(t),
                    None => match p.get("Defined").map(|s| s.as_str()) {
                        None | Some("You") => PlayerRef::You,
                        Some("Player") => PlayerRef::EachPlayer,
                        Some("Player.Opponent") => PlayerRef::EachOpponent,
                        Some(d) => {
                            fail(format!("ChangeZoneAll graveyard of {d}"));
                            return None;
                        }
                    },
                };
                let to = match p.get("Destination")?.as_str() {
                    "Battlefield" => "battlefield",
                    "Hand" => "hand",
                    "Library" => "library",
                    "Exile" => "exile",
                    d => {
                        fail(format!("ChangeZoneAll graveyard to {d}"));
                        return None;
                    }
                };
                let mut filter = valid(p.get("ChangeType").map(|s| s.as_str()).unwrap_or("Card"))?;
                if who == PlayerRef::You {
                    filter.controller = None;
                }
                out.push(Effect::MoveAllFromGraveyard {
                    who,
                    filter,
                    to: to.into(),
                });
            }
            "ChangeZoneAll" => {
                allow!("Origin", "Destination", "ChangeType");
                if p.get("Origin")? != "Battlefield" {
                    fail(format!(
                        "ChangeZoneAll from {}",
                        p.get("Origin").cloned().unwrap_or_default()
                    ));
                    return None;
                }
                let what = ObjRef::Each(valid(p.get("ChangeType")?)?);
                out.push(match p.get("Destination")?.as_str() {
                    "Exile" => Effect::Exile { what },
                    "Hand" => Effect::Bounce { what },
                    _ => return None,
                });
            }
            "Mana"
                if p.get("Amount")
                    .map(|a| a.parse::<u32>().is_err())
                    .unwrap_or(false)
                    || p.get("Produced")
                        .map(|s| s.starts_with("Combo") || s == "Chosen")
                        .unwrap_or(false) =>
            {
                // "Add {R} for each creature you control", "two mana in any combination".
                allow!("Produced", "Amount");
                if p.get("Defined").map(|d| d != "You").unwrap_or(false) {
                    fail("mana for another player");
                    return None;
                }
                tgt = self.add_target(&p)?;
                let _ = tgt;
                let n = self.amount(p.get("Amount"), 1)?;
                let prod = p.get("Produced")?.as_str();
                let all = crate::mana::ManaTypeSet::of(&ManaType::COLORS);
                let (per, set, chosen) = match prod {
                    "Chosen" => (vec![], None, true),
                    "Any" | "Combo Any" => (vec![], Some(all), false),
                    c if c.starts_with("Combo ") => {
                        let v: Option<Vec<ManaType>> = c[6..]
                            .split_whitespace()
                            .map(ManaType::from_letter)
                            .collect();
                        (vec![], Some(crate::mana::ManaTypeSet::of(&v?)), false)
                    }
                    c => {
                        let v: Option<Vec<ManaType>> =
                            c.split_whitespace().map(ManaType::from_letter).collect();
                        (v?, None, false)
                    }
                };
                if set.is_some() {
                    self.notes.push(
                        "the mana's colors are chosen by a fixed rule (a commander color)".into(),
                    );
                }
                out.push(Effect::AddManaN {
                    per,
                    n,
                    set,
                    chosen,
                });
            }
            "Mana" => {
                // Rituals: "SP$ Mana | Produced$ R | Amount$ 3"
                allow!("Produced", "Amount");
                let n: u32 = p.get("Amount").map(|s| s.parse().ok()).unwrap_or(Some(1))?;
                let prod = p.get("Produced")?;
                if prod == "Any" {
                    out.push(Effect::AddMana {
                        produce: vec![],
                        any_color: n,
                    });
                } else {
                    let mut v = vec![];
                    for t in prod.split_whitespace() {
                        v.push(ManaType::from_letter(t)?);
                    }
                    let mut all = vec![];
                    for _ in 0..n {
                        all.extend(v.iter().copied());
                    }
                    out.push(Effect::AddMana {
                        produce: all,
                        any_color: 0,
                    });
                }
            }
            "RearrangeTopOfLibrary" => {
                allow!("NumCards", "MayShuffle");
                let n: u32 = p.get("NumCards")?.parse().ok()?;
                self.notes.push(
                    "rearranging the top cards (and the optional shuffle) is modeled as scry"
                        .into(),
                );
                self.approx = true;
                out.push(Effect::Scry { n });
            }
            "Dig" => {
                allow!(
                    "DigNum",
                    "ChangeNum",
                    "ChangeValid",
                    "DestinationZone",
                    "DestinationZone2",
                    "LibraryPosition2",
                    "Optional",
                    "RestRandomOrder",
                    "ForceRevealToController",
                    "Reveal",
                    "NoMove",
                    "Defined",
                    "LibraryPosition",
                    "Tapped",
                    "SkipReorder",
                    "ChangeValidDesc",
                    "PrimaryPrompt",
                    "PromptToSkipOptionalAbility",
                    "OptionalAbilityPrompt",
                    "NoLooking",
                    "ExileFaceDown",
                    "GainControl"
                );
                if p.get("DestinationZone").map(|s| s.as_str()) == Some("Exile")
                    && p.get("ChangeNum").map(|s| s == "All").unwrap_or(false)
                    && !p.contains_key("ChangeValid")
                    && !p.contains_key("ValidTgts")
                    && !p.contains_key("ExileFaceDown")
                    && p.get("Defined").map(|s| s == "You").unwrap_or(true)
                {
                    // Impulse draw: exile the top N; an Effect sub-ability grants "may play".
                    let n = self.amount(p.get("DigNum"), 1)?;
                    let mut duration = 3u8;
                    let mut next = p.get("SubAbility").cloned();
                    if let Some(sub) = next.clone() {
                        let sp = params(self.face.svars.get(&sub)?);
                        if sp.get("DB").map(|s| s == "Effect").unwrap_or(false) {
                            let st_name = sp.get("StaticAbilities")?;
                            let stp = params(self.face.svars.get(st_name)?);
                            let play_static =
                                stp.get("MayPlay").map(|s| s == "True").unwrap_or(false)
                                    && stp
                                        .get("AffectedZone")
                                        .map(|s| s == "Exile")
                                        .unwrap_or(false)
                                    && stp
                                        .get("Affected")
                                        .map(|s| s == "Card.IsRemembered")
                                        .unwrap_or(false)
                                    && !stp.contains_key("MayPlayWithoutManaCost")
                                    && !stp.contains_key("MayPlayAltManaCost")
                                    && !stp.contains_key("MayPlayIgnoreType");
                            let extra_keys = sp.keys().any(|k| {
                                ![
                                    "DB",
                                    "StaticAbilities",
                                    "Duration",
                                    "RememberObjects",
                                    "ForgetOnMoved",
                                    "ExileOnMoved",
                                    "SubAbility",
                                    "StackDescription",
                                    "SpellDescription",
                                ]
                                .contains(&k.as_str())
                            });
                            if !play_static || extra_keys || st_name.contains(',') {
                                fail("impulse play permission variant");
                                return None;
                            }
                            duration = match sp.get("Duration").map(|s| s.as_str()) {
                                None => 0,
                                Some("UntilTheEndOfYourNextTurn")
                                | Some("UntilEndOfYourNextTurn") => 1,
                                Some("Permanent") => 2,
                                Some(d) => {
                                    fail(format!("impulse duration {d}"));
                                    return None;
                                }
                            };
                            next = sp.get("SubAbility").cloned();
                        }
                    }
                    out.push(Effect::ImpulseExile { n, duration });
                    self.remembered = p.contains_key("RememberChanged");
                    self.peeked_one = false;
                    self.remembered_target = false;
                    if let Some(sub) = next {
                        let body = self.face.svars.get(&sub)?.clone();
                        out.extend(self.effects(&body, depth + 1)?);
                    }
                    return Some(out);
                }
                if p.contains_key("NoMove") {
                    fail("Dig destination NoMove");
                    return None;
                }
                let zone =
                    |z: Option<&String>, pos: Option<&String>, default: &str| -> Option<String> {
                        Some(match z.map(|s| s.as_str()).unwrap_or(default) {
                            "Hand" => "hand".into(),
                            "Battlefield" => "battlefield".into(),
                            "Exile" => "exile".into(),
                            "Graveyard" => "graveyard".into(),
                            "Library" => {
                                let pos: i32 = pos.map(|s| s.parse().ok()).unwrap_or(Some(-1))?;
                                if pos != 0 && pos != -1 {
                                    fail("Dig library position");
                                    return None;
                                }
                                format!("library:{pos}")
                            }
                            d => {
                                fail(format!("Dig destination {d}"));
                                return None;
                            }
                        })
                    };
                let to = zone(p.get("DestinationZone"), p.get("LibraryPosition"), "Hand")?;
                let rest = zone(
                    p.get("DestinationZone2"),
                    p.get("LibraryPosition2"),
                    "Library",
                )?;
                tgt = self.add_target(&p)?;
                let who = self.player(&p, tgt)?;
                let n = self.amount(p.get("DigNum"), 1)?;
                let (take, all) = match p.get("ChangeNum").map(|s| s.as_str()) {
                    None => (Some(Amount::N(1)), false),
                    Some("All") => (None, true),
                    Some("Any") => (None, false),
                    Some(x) => (Some(self.amount(Some(&x.to_string()), 1)?), false),
                };
                let several = matches!(who, PlayerRef::EachPlayer | PlayerRef::EachOpponent);
                if several && !all {
                    fail("Dig with a choice in several libraries");
                    return None;
                }
                if who != PlayerRef::You
                    && to == "battlefield"
                    && !p.get("GainControl").map(|s| s == "True").unwrap_or(false)
                {
                    fail("Dig onto the battlefield under its owner's control");
                    return None;
                }
                let filter = match p.get("ChangeValid") {
                    Some(v) => valid(v)?,
                    None => Selector::default(),
                };
                let random_order = p.contains_key("RestRandomOrder");
                let fixed_n = match &n {
                    Amount::N(k) => Some(*k),
                    _ => None,
                };
                let fixed_take = match (&take, all) {
                    (Some(Amount::N(k)), _) => Some(*k),
                    _ => None,
                };
                let rest_many = match (fixed_n, fixed_take) {
                    (Some(n), Some(t)) => n - t > 1,
                    _ => true,
                };
                if rest == "library:0" && !random_order && rest_many {
                    self.notes
                        .push("the cards put back on top keep their order (not chosen)".into());
                }
                if p.contains_key("ExileFaceDown") {
                    self.notes
                        .push("cards exiled face down are exiled face up".into());
                }
                out.push(Effect::DigEx {
                    who,
                    n,
                    take,
                    all,
                    filter,
                    optional: p.contains_key("Optional"),
                    to,
                    tapped: p.contains_key("Tapped"),
                    rest,
                    random_order,
                });
            }
            "Play" => {
                allow!(
                    "Valid",
                    "ValidZone",
                    "ValidSA",
                    "WithoutManaCost",
                    "Controller",
                    "Amount",
                    "ReplaceGraveyard",
                    "ForgetPlayed",
                    "ShowCardToActivator",
                    "DefinedDesc",
                    "ValidTgtsDesc"
                );
                if let Some(c) = p.get("Controller") {
                    if c != "You" {
                        fail(format!("Play controller {c}"));
                        return None;
                    }
                }
                let spells_only = match p.get("ValidSA").map(|s| s.as_str()) {
                    None => false,
                    Some("Spell") => true,
                    Some(v) => {
                        fail(format!("Play ValidSA {v}"));
                        return None;
                    }
                };
                let exile_after = match p.get("ReplaceGraveyard").map(|s| s.as_str()) {
                    None => false,
                    Some("Exile") => true,
                    Some(z) => {
                        fail(format!("Play ReplaceGraveyard {z}"));
                        return None;
                    }
                };
                let free = p.contains_key("WithoutManaCost");
                let n = match p.get("Amount").map(|s| s.as_str()) {
                    None => Some(Amount::N(1)),
                    Some("All") => None,
                    Some(x) => Some(self.amount(Some(&x.to_string()), 1)?),
                };
                let (what, zone, filter) = if let Some(v) = p.get("Valid") {
                    let zone = match p.get("ValidZone").map(|s| s.as_str()).unwrap_or("Hand") {
                        "Hand" => "hand",
                        "Graveyard" => "graveyard",
                        "Exile" => "exile",
                        z => {
                            fail(format!("Play from zone {z}"));
                            return None;
                        }
                    };
                    if v.contains("IsRemembered") {
                        if !self.remembered {
                            fail("Play of remembered cards");
                            return None;
                        }
                        let v2 = v
                            .replace("+IsRemembered", "")
                            .replace(".IsRemembered", "")
                            .replace("IsRemembered", "Card");
                        (Some(ObjRef::Previous), zone.to_string(), valid(&v2)?)
                    } else {
                        let mut f = valid(v)?;
                        if zone == "hand" && f.controller.is_none() {
                            f.controller = Some(Who::You);
                        }
                        (None, zone.to_string(), f)
                    }
                } else {
                    if p.contains_key("ValidTgts") {
                        if p.get("TgtZone").map(|s| s.as_str()) != Some("Graveyard") {
                            fail("Play of a target outside a graveyard");
                            return None;
                        }
                    }
                    tgt = self.add_target(&p)?;
                    if tgt.is_none() && !p.contains_key("Defined") {
                        fail("Play without cards");
                        return None;
                    }
                    let what = self.obj(&p, tgt)?;
                    let what = if what == ObjRef::This {
                        ObjRef::SelfCard
                    } else {
                        what
                    };
                    (Some(what), String::new(), Selector::default())
                };
                if !spells_only {
                    self.notes
                        .push("lands among the cards are not played (only spells are cast)".into());
                }
                if exile_after {
                    self.notes.push(
                        "'exile it instead of the graveyard' applies when it resolves, not when countered"
                            .into(),
                    );
                }
                out.push(Effect::CastFromEffect {
                    what,
                    zone,
                    filter,
                    n,
                    optional: p.get("Optional").map(|s| s == "True").unwrap_or(false),
                    free,
                    exile_after,
                });
            }
            "GenericChoice" => {
                allow!(
                    "Choices",
                    "AtRandom",
                    "FallbackAbility",
                    "ShowChoice",
                    "ChoicePrompt",
                    "TempRemember"
                );
                let bind = match p.get("TempRemember").map(|s| s.as_str()) {
                    None => false,
                    Some("Chooser") if !self.iter_player => true,
                    Some(t) => {
                        fail(format!("GenericChoice TempRemember {t}"));
                        return None;
                    }
                };
                if p.get("AtRandom").map(|s| s != "True").unwrap_or(false) {
                    fail("GenericChoice AtRandom variant");
                    return None;
                }
                tgt = self.add_target(&p)?;
                let player_tgt = tgt.filter(|&t| {
                    matches!(
                        self.targets[t as usize].kind,
                        TargetKind::Player | TargetKind::Opponent
                    )
                });
                // Object targets are used by the options; the chooser is Defined (default you).
                let who = match player_tgt {
                    Some(t) if !p.contains_key("Defined") => PlayerRef::Target(t),
                    _ => self.player(&p, None)?,
                };
                let saved_remembered = self.remembered;
                let one = |tx: &mut Self, name: &str| -> Option<(String, Vec<Effect>)> {
                    let body = tx.face.svars.get(name.trim())?.clone();
                    let had = tx.targets.len();
                    tx.remembered = saved_remembered;
                    // "TempRemember$ Chooser": "Remembered" players are the chooser.
                    tx.iter_player |= bind;
                    let effs = tx.effects(&body, depth + 1);
                    if bind {
                        tx.iter_player = false;
                    }
                    let effs = effs?;
                    if tx.targets.len() > had {
                        fail("GenericChoice option with targets");
                        return None;
                    }
                    let bp = params(&body);
                    let label = bp.get("SpellDescription").cloned().unwrap_or_else(|| {
                        effs.iter().map(describe).collect::<Vec<_>>().join(", ")
                    });
                    Some((label, effs))
                };
                let mut options = vec![];
                for name in p.get("Choices")?.split(',') {
                    options.push(one(self, name)?);
                }
                let fallback = match p.get("FallbackAbility") {
                    Some(f) => one(self, f)?.1,
                    None => vec![],
                };
                self.remembered = saved_remembered;
                if options.is_empty() {
                    fail("GenericChoice without choices");
                    return None;
                }
                out.push(Effect::ChooseOne {
                    who,
                    options,
                    fallback,
                    random: p.contains_key("AtRandom"),
                    bind,
                });
            }
            "TwoPiles" => {
                allow!(
                    "DefinedCards",
                    "Separator",
                    "Chooser",
                    "ChosenPile",
                    "UnchosenPile",
                    "FaceDown",
                    "Zone"
                );
                if !(p
                    .get("DefinedCards")
                    .map(|s| s == "Remembered")
                    .unwrap_or(false)
                    && self.remembered)
                    || p.get("Zone").map(|z| z != "Library").unwrap_or(false)
                {
                    fail("TwoPiles of other cards");
                    return None;
                }
                tgt = self.add_target(&p)?;
                let sep_ok = matches!(
                    p.get("Separator").map(|s| s.as_str()),
                    Some("Opponent") | Some("You") | Some("Targeted") | Some("TargetedPlayer")
                );
                if !sep_ok {
                    fail("TwoPiles separator");
                    return None;
                }
                let chooser = match p.get("Chooser").map(|s| s.as_str()) {
                    None => self.player(&p, tgt)?,
                    Some("You") => PlayerRef::You,
                    Some("Opponent") => {
                        self.notes
                            .push("'an opponent' chooses: the first opponent in turn order".into());
                        PlayerRef::EachOpponent
                    }
                    Some("Targeted") | Some("TargetedPlayer") if tgt.is_some() => {
                        PlayerRef::Target(tgt?)
                    }
                    Some(c) => {
                        fail(format!("TwoPiles chooser {c}"));
                        return None;
                    }
                };
                self.notes.push(
                    "the piles are separated by a fixed rule: the highest mana value card alone"
                        .into(),
                );
                let pile = |tx: &mut Self, k: &str| -> Option<Vec<Effect>> {
                    match p.get(k) {
                        None => Some(vec![]),
                        Some(n) => {
                            let body = tx.face.svars.get(n)?.clone();
                            tx.remembered = true;
                            let had = tx.targets.len();
                            let e = tx.effects(&body, depth + 1)?;
                            if tx.targets.len() > had {
                                fail("TwoPiles pile with targets");
                                return None;
                            }
                            Some(e)
                        }
                    }
                };
                let chosen = pile(self, "ChosenPile")?;
                let unchosen = pile(self, "UnchosenPile")?;
                out.push(Effect::TwoPiles {
                    what: ObjRef::Previous,
                    chooser,
                    chosen,
                    unchosen,
                });
            }
            "SacrificeAll" => {
                allow!("ValidCards");
                if p.contains_key("Defined") {
                    fail("SacrificeAll Defined");
                    return None;
                }
                out.push(Effect::SacrificeAll {
                    filter: valid(p.get("ValidCards")?)?,
                });
            }
            "ChooseCard" => {
                let mut target_only = false;
                allow!(
                    "Choices",
                    "ChoiceZone",
                    "Amount",
                    "MinAmount",
                    "ControlledByPlayer",
                    "AtRandom",
                    "RememberChosen",
                    "ChooseEach",
                    "ChoiceTitle",
                    "ChoiceDesc",
                    "FromDesc",
                    "RevealTitle",
                    "Secretly",
                    "LockInText",
                    "ChoiceTitleAppend"
                );
                tgt = self.add_target(&p)?;
                if let Some(t) = tgt {
                    if !matches!(
                        self.targets[t as usize].kind,
                        TargetKind::Player | TargetKind::Opponent
                    ) {
                        // "Choose target creature": only targets; the sub-abilities use them.
                        if p.keys().any(|k| {
                            matches!(
                                k.as_str(),
                                "Choices"
                                    | "ChoiceZone"
                                    | "Amount"
                                    | "MinAmount"
                                    | "ControlledByPlayer"
                                    | "AtRandom"
                                    | "RememberChosen"
                                    | "ChooseEach"
                            )
                        }) || self.multi > 1
                        {
                            fail("ChooseCard with object targets");
                            return None;
                        }
                        target_only = true;
                    }
                }
                if target_only {
                    // Nothing else happens here.
                } else {
                    let who = self.player(&p, tgt)?;
                    let last_tgt = self.targets.len().checked_sub(1).map(|x| x as u8);
                    // "...TargetedPlayerCtrl": only cards of the targeted player.
                    let mut of: Option<PlayerRef> = None;
                    let choices = p.get("Choices").map(|s| s.as_str()).unwrap_or("Card");
                    let mut alts = vec![];
                    for alt in choices.split(',') {
                        let (head, props) = alt.split_once('.').unwrap_or((alt, ""));
                        let mut keep = vec![];
                        for q in props.split('+').filter(|q| !q.is_empty()) {
                            let r = match q {
                                "TargetedPlayerCtrl" => last_tgt.map(PlayerRef::Target),
                                "RememberedPlayerCtrl" if self.iter_player => {
                                    Some(PlayerRef::Iterated)
                                }
                                _ => {
                                    keep.push(q);
                                    continue;
                                }
                            };
                            let Some(r) = r else {
                                fail(format!("ChooseCard choices {q}"));
                                return None;
                            };
                            if of.as_ref().map(|o| *o != r).unwrap_or(false) {
                                fail("ChooseCard choices of different players");
                                return None;
                            }
                            of = Some(r);
                        }
                        alts.push(if keep.is_empty() {
                            head.to_string()
                        } else {
                            format!("{head}.{}", keep.join("+"))
                        });
                    }
                    let filter = valid(&alts.join(","))?;
                    let mut own = false;
                    match p.get("ControlledByPlayer").map(|s| s.as_str()) {
                        None => {}
                        Some("Chooser") => own = true,
                        Some("Targeted") | Some("TargetedPlayer") if last_tgt.is_some() => {
                            of = last_tgt.map(PlayerRef::Target)
                        }
                        Some("You") => of = Some(PlayerRef::You),
                        Some(c) => {
                            fail(format!("ChooseCard ControlledByPlayer {c}"));
                            return None;
                        }
                    }
                    let zone = match p.get("ChoiceZone").map(|s| s.as_str()) {
                        None | Some("Battlefield") => "battlefield",
                        Some("Hand") => "hand",
                        Some("Graveyard") => "graveyard",
                        Some("Exile") => "exile",
                        Some(z) => {
                            fail(format!("ChooseCard zone {z}"));
                            return None;
                        }
                    };
                    let mandatory = p.get("Mandatory").map(|s| s == "True").unwrap_or(false);
                    let random = p.get("AtRandom").map(|s| s == "True").unwrap_or(false);
                    let mut each_type = vec![];
                    let (n, min) = if let Some(each) = p.get("ChooseEach") {
                        for t in each.split(" & ") {
                            match ctype(t.trim()) {
                                Some(Some(ct)) => each_type.push(ct),
                                _ => {
                                    fail(format!("ChooseCard ChooseEach {each}"));
                                    return None;
                                }
                            }
                        }
                        (Amount::N(1), Amount::N(mandatory as i32))
                    } else {
                        if p.get("Amount").map(|s| s == "Random").unwrap_or(false) {
                            fail("ChooseCard random amount");
                            return None;
                        }
                        let n = self.amount(p.get("Amount"), 1)?;
                        let min = match p.get("MinAmount") {
                            _ if !mandatory => Amount::N(0),
                            Some(m) => self.amount(Some(m), 0)?,
                            None => n.clone(),
                        };
                        (n, min)
                    };
                    self.chosen_zone = Some(zone.to_string());
                    out.push(Effect::ChooseCards {
                        who,
                        zone: zone.into(),
                        filter,
                        n,
                        min,
                        own,
                        of,
                        each_type,
                        random,
                        harmful: false,
                        remember: p.contains_key("RememberChosen"),
                    });
                }
            }
            "Charm" => {
                fail("api Charm (in ability/trigger)");
                return None;
            }
            "Cleanup" => {}
            "SetState" => {
                allow!("Mode");
                let flip = match p.get("Mode").map(|s| s.as_str()) {
                    Some("Transform") => false,
                    Some("Flip") => true,
                    m => {
                        fail(format!("SetState mode {}", m.unwrap_or("none")));
                        return None;
                    }
                };
                if p.contains_key("ValidTgts")
                    || p.get("Defined").map(|d| d != "Self").unwrap_or(false)
                {
                    fail("SetState of another object");
                    return None;
                }
                out.push(Effect::Kw(crate::kwext::KwEffect::SetState { flip }));
            }
            other => {
                fail(format!("api {other}"));
                return None;
            }
        }
        if let Some(t) = &enter_transformed {
            kw::enter_transformed(t, &mut out)?;
        }
        if let Some(d) = &replace_dying {
            self.kw_replace_dying(d, &api, &p, n_targets_before, &mut out)?;
        }
        if let (Some(uc), true, true) = (
            p.get("UnlessCost"),
            p.get("UnlessSwitched")
                .map(|s| s == "True")
                .unwrap_or(false),
            matches!(p.get("UnlessPayer").map(|s| s.as_str()), None | Some("You")),
        ) {
            // "You may pay {N}. If you do, ...".
            match mana_cost(uc).filter(|_| {
                uc.split_whitespace().all(|t| {
                    t.chars()
                        .all(|ch| ch.is_ascii_digit() || "WUBRGC".contains(ch))
                })
            }) {
                Some(cost) => out = vec![Effect::PayThen { cost, effects: out }],
                None => {
                    let cost = self.cost_x(uc)?;
                    out = vec![Effect::UnlessX {
                        payer: PlayerRef::You,
                        cost,
                        effects: out,
                        pay_then: true,
                    }];
                }
            }
        } else if let (Some(uc), false) = (p.get("UnlessCost"), api == "Counter") {
            if p.contains_key("UnlessSwitched") {
                fail("param UnlessSwitched");
                return None;
            }
            let payer = match p.get("UnlessPayer").map(|s| s.as_str()) {
                Some("TriggeredActivator")
                | Some("TriggeredCardController")
                | Some("TriggeredPlayer") => PlayerRef::EventPlayer,
                Some("TargetedController") | Some("Targeted") => {
                    PlayerRef::Target(self.targets.len().checked_sub(1)? as u8)
                }
                Some("Remembered") if self.iter_player => PlayerRef::Iterated,
                other => {
                    fail(format!("UnlessPayer {}", other.unwrap_or("none")));
                    return None;
                }
            };
            match mana_cost(uc).filter(|_| {
                uc.split_whitespace().all(|t| {
                    t.chars()
                        .all(|ch| ch.is_ascii_digit() || "WUBRGC".contains(ch))
                })
            }) {
                Some(cost) => {
                    out = vec![Effect::Unless {
                        payer,
                        cost,
                        effects: out,
                    }]
                }
                None => {
                    let cost = self.cost_x(uc)?;
                    out = vec![Effect::UnlessX {
                        payer,
                        cost,
                        effects: out,
                        pay_then: false,
                    }];
                }
            }
        }
        if self.multi > 1 {
            // Apply the same effect to each additional target.
            let base = out.clone();
            let gate = |e: Vec<Effect>, j: usize, x: bool| -> Vec<Effect> {
                if x {
                    vec![Effect::If {
                        condition: Condition::XAtLeast(j as u32 + 1),
                        effects: e,
                        otherwise: vec![],
                    }]
                } else {
                    e
                }
            };
            out = gate(base.clone(), 0, self.multi_x);
            for j in 1..self.multi {
                let mut e = base.clone();
                offset_targets(&mut e, j as u8);
                out.extend(gate(e, j, self.multi_x));
            }
            self.multi = 0;
            self.multi_x = false;
        }
        if p.get("OptionalDecider")
            .map(|s| s == "You")
            .unwrap_or(false)
            || p.get("Optional").map(|s| s == "True").unwrap_or(false)
        {
            out = vec![Effect::May { effects: out }];
        }
        match p.get("Condition").map(|s| s.as_str()) {
            None => {}
            Some("Kicked") => {
                out = vec![Effect::If {
                    condition: Condition::Kicked,
                    effects: out,
                    otherwise: vec![],
                }]
            }
            Some(c) => {
                fail(format!("effect condition {c}"));
                return None;
            }
        }
        // "If ...": a resolution-time condition on this effect.
        if let Some(def) = p.get("ConditionDefined") {
            // "If the remembered/targeted card is a creature ...".
            let what = match def.as_str() {
                "Remembered" | "RememberedLKI" if self.remembered => ObjRef::Previous,
                "ChosenCard" => ObjRef::Chosen,
                "Targeted" | "ParentTarget" => {
                    ObjRef::Target(self.targets.len().checked_sub(1)? as u8)
                }
                "Self" => ObjRef::This,
                d => {
                    fail(format!("condition on defined {d}"));
                    return None;
                }
            };
            let filter = valid(
                p.get("ConditionPresent")
                    .map(|s| s.as_str())
                    .unwrap_or("Card"),
            )?;
            let cmp = p
                .get("ConditionCompare")
                .map(|s| s.as_str())
                .unwrap_or("GE1");
            let (op, n) = cmp.split_at(2);
            let n: u32 = n.parse().ok()?;
            let (min, max) = match op {
                "GE" => (n, None),
                "EQ" => (n, Some(n)),
                "LE" => (0, Some(n)),
                "LT" => (0, Some(n.checked_sub(1)?)),
                "GT" => (n + 1, None),
                _ => {
                    fail("condition compare");
                    return None;
                }
            };
            out = vec![Effect::If {
                condition: Condition::DefinedMatches {
                    what,
                    filter,
                    min,
                    max,
                },
                effects: out,
                otherwise: vec![],
            }];
        } else if p.contains_key("ConditionCheckSVar") || p.contains_key("ConditionPresent") {
            let mut q: BTreeMap<String, String> = BTreeMap::new();
            for (from, to) in [
                ("ConditionCheckSVar", "CheckSVar"),
                ("ConditionSVarCompare", "SVarCompare"),
                ("ConditionPresent", "IsPresent"),
                ("ConditionCompare", "PresentCompare"),
            ] {
                if let Some(v) = p.get(from) {
                    q.insert(to.to_string(), v.clone());
                }
            }
            let ctx_amount = q
                .get("CheckSVar")
                .and_then(|k| self.face.svars.get(k))
                .filter(|b| {
                    !q.contains_key("IsPresent") && b.starts_with("Remembered")
                        || !q.contains_key("IsPresent") && b.starts_with("Targeted")
                })
                .cloned();
            let cond = match ctx_amount {
                Some(body) => {
                    let amount = self.svar_value(&body)?;
                    let (min, max) = cmp_range(q.get("SVarCompare"))?;
                    Some(Condition::AmountIn { amount, min, max })
                }
                None => condition(&q, self.face)?,
            };
            if let Some(c) = cond {
                out = vec![Effect::If {
                    condition: c,
                    effects: out,
                    otherwise: vec![],
                }];
            }
        }
        // Objects moved by this effect are "remembered" for the next effect in the chain.
        let api_remembers = match api.as_str() {
            "Destroy" | "DestroyAll" => p.contains_key("RememberDestroyed"),
            "Discard" => p.contains_key("RememberDiscarded"),
            "Sacrifice" => p.contains_key("RememberSacrificed"),
            // The created tokens (one token script; with several, only the last would be
            // remembered, so those fail below).
            "Token" => p.contains_key("RememberTokens"),
            _ => false,
        };
        if api == "Token"
            && p.contains_key("RememberTokens")
            && p.get("TokenScript")
                .map(|s| s.contains(','))
                .unwrap_or(false)
        {
            fail("remembered tokens from several token scripts");
            return None;
        }
        // Forge's remembered list lasts until a Cleanup clears it: effects that neither move
        // objects nor remember anything keep the previous effect's objects available.
        // Moving the remembered target (exile it, then return it) leaves the moved card in the
        // previous list; later "Remembered" references follow it there, not the stale target.
        if std::env::var_os("DUMP_FX").is_some() {
            eprintln!(
                "FX {api} remembered={} rt={} out={:?}",
                self.remembered, self.remembered_target, out
            );
        }
        let moved_target = self.remembered
            && self.remembered_target
            && !p.keys().any(|k| k.starts_with("Remember"))
            && !out.is_empty()
            && out.iter().all(|e| {
                matches!(
                    e,
                    Effect::MoveTo {
                        what: ObjRef::Target(_),
                        ..
                    } | Effect::ReturnToBattlefield {
                        what: ObjRef::Target(_),
                        ..
                    } | Effect::Exile {
                        what: ObjRef::Target(_)
                    }
                )
            });
        let keep = self.remembered
            && !p.keys().any(|k| k.starts_with("Remember"))
            && !(api == "Cleanup" && p.contains_key("ClearRemembered"))
            && (moved_target || out.iter().all(keeps_previous));
        let (was_target, was_peek) = (self.remembered_target, self.peeked_one);
        self.remembered = keep
            || api_remembers
            || p.contains_key("RememberChanged")
            || p.contains_key("RememberTargets")
            || p.contains_key("RememberLKI")
            || (matches!(api.as_str(), "PeekAndReveal" | "RevealHand" | "Reveal")
                && (p.contains_key("RememberRevealed") || p.contains_key("RememberPeeked")));
        self.peeked_one = self.remembered && peek_one;
        self.remembered_target = self.remembered && self.targets.len() > n_targets_before;
        if api == "ChooseCard" && p.contains_key("RememberChosen") {
            self.remembered = true;
        }
        if keep {
            self.peeked_one = was_peek;
            self.remembered_target = was_target && !moved_target;
        }
        if let Some(sub) = p.get("SubAbility") {
            let body = self.face.svars.get(sub)?.clone();
            out.extend(self.effects(&body, depth + 1)?);
        }
        if api == "ChooseCard" {
            mark_choice_harm(&mut out);
        }
        Some(out)
    }
}

/// Is an effect on these objects bad for them (destroy, exile, sacrifice, damage, ...)?
/// None when the effect does not refer to them.
fn harms(e: &Effect, is_them: &dyn Fn(&ObjRef) -> bool) -> Option<bool> {
    use Effect::*;
    match e {
        Destroy { what }
        | Exile { what }
        | Bounce { what }
        | Tap { what }
        | SacrificeObj { what }
        | PutOnLibrary { what, .. }
        | GainControl { what, .. }
        | ExileLinked { what }
        | SkipNextUntap { what }
        | AtEndStep { what, .. }
            if is_them(what) =>
        {
            Some(true)
        }
        SacrificeAll { filter } if is_them(&ObjRef::Each(filter.clone())) => Some(true),
        DamageFrom {
            to: DamageTo::Objects(o),
            ..
        } if is_them(o) => Some(true),
        AddCounters {
            what,
            kind: crate::state::CounterKind::MinusOne,
            ..
        } if is_them(what) => Some(true),
        PumpBy { what, negate, .. } if is_them(what) => Some(negate.0 || negate.1),
        Pump {
            what,
            power,
            toughness,
            ..
        } if is_them(what) => Some(*power < 0 || *toughness < 0),
        Untap { what }
        | AddCounters { what, .. }
        | AddNamedCounters { what, .. }
        | ReturnToBattlefield { what, .. }
        | CopyToken { what, .. }
        | GainProtection { what, .. }
        | Regenerate { what }
        | Animate { what, .. }
            if is_them(what) =>
        {
            Some(false)
        }
        If {
            effects, otherwise, ..
        } => effects
            .iter()
            .chain(otherwise.iter())
            .find_map(|x| harms(x, is_them)),
        May { effects } | PayThen { effects, .. } | Unless { effects, .. } => {
            effects.iter().find_map(|x| harms(x, is_them))
        }
        _ => None,
    }
}

/// Set the chooser hint of the first `ChooseCards` in `out` from the effects after it: the
/// chosen cards are harmed ("destroy the chosen creature") or spared ("destroy all others").
fn mark_choice_harm(out: &mut [Effect]) {
    let Some(i) = out
        .iter()
        .position(|e| matches!(e, Effect::ChooseCards { .. }))
    else {
        return;
    };
    let chosen = |o: &ObjRef| {
        matches!(o, ObjRef::Chosen)
            || matches!(o, ObjRef::Each(s) if s.chosen_card == Some(true)
                || s.or.iter().any(|x| x.chosen_card == Some(true)))
    };
    let others = |o: &ObjRef| {
        matches!(o, ObjRef::Each(s) if s.chosen_card == Some(false)
            || s.or.iter().any(|x| x.chosen_card == Some(false)))
    };
    let mut verdict = None;
    for e in &out[i + 1..] {
        if let Some(h) = harms(e, &chosen) {
            verdict = Some(h);
            break;
        }
        if let Some(h) = harms(e, &others) {
            verdict = Some(!h);
            break;
        }
    }
    if let Effect::ChooseCards { harmful, .. } = &mut out[i] {
        *harmful = verdict.unwrap_or(false);
    }
}

/// Effects that neither move objects nor change the resolution's remembered objects.
fn keeps_previous(e: &Effect) -> bool {
    match e {
        Effect::Draw { .. }
        | Effect::GainLife { .. }
        | Effect::LoseLife { .. }
        | Effect::DamageTarget { .. }
        | Effect::DamagePlayers { .. }
        | Effect::DamageEach { .. }
        | Effect::DamageFrom { .. }
        | Effect::Tap { .. }
        | Effect::Untap { .. }
        | Effect::Pump { .. }
        | Effect::PumpBy { .. }
        | Effect::AddCounters { .. }
        | Effect::AddNamedCounters { .. }
        | Effect::PlayerCounters { .. }
        | Effect::AddMana { .. }
        | Effect::GainProtection { .. } => true,
        // Moving the remembered cards re-points the remembered list at them (Forge keeps
        // remembering the same cards across the move).
        Effect::MoveTo {
            what: ObjRef::Previous,
            ..
        }
        | Effect::ReturnToBattlefield {
            what: ObjRef::Previous,
            ..
        }
        | Effect::Exile {
            what: ObjRef::Previous,
        } => true,
        Effect::If {
            effects, otherwise, ..
        } => effects.iter().all(keeps_previous) && otherwise.iter().all(keeps_previous),
        Effect::May { effects }
        | Effect::Unless { effects, .. }
        | Effect::PayThen { effects, .. } => effects.iter().all(keeps_previous),
        _ => false,
    }
}

fn event_player_is_you(effs: &mut [Effect]) {
    fn fix(p: &mut PlayerRef) {
        if *p == PlayerRef::EventPlayer {
            *p = PlayerRef::You;
        }
    }
    for e in effs.iter_mut() {
        match e {
            Effect::Draw { who, .. }
            | Effect::Discard { who, .. }
            | Effect::GainLife { who, .. }
            | Effect::LoseLife { who, .. }
            | Effect::DamagePlayers { who, .. }
            | Effect::Sacrifice { who, .. }
            | Effect::Mill { who, .. }
            | Effect::Search { who, .. }
            | Effect::ExileGraveyard { who } => fix(who),
            Effect::May { effects } => event_player_is_you(effects),
            Effect::Unless { payer, effects, .. } => {
                fix(payer);
                event_player_is_you(effects)
            }
            Effect::PayThen { effects, .. } => event_player_is_you(effects),
            _ => {}
        }
    }
}

/// Map a Forge token script name like "c_1_1_a_thopter_flying" to a token spec.
/// Uses the bundled token table for named artifacts, otherwise decodes the name.
pub fn token_spec(script: &str) -> Option<TokenSpec> {
    let named = [
        ("c_a_treasure_sac", "Treasure"),
        ("c_a_food_sac", "Food"),
        ("c_a_clue_draw", "Clue"),
        ("c_a_blood_draw", "Blood"),
        ("c_a_gold_sac", "Gold"),
        ("c_a_map_sac_explore", "Map"),
    ];
    if let Some((_, n)) = named.iter().find(|(k, _)| *k == script) {
        return crate::parser::predefined_token(n);
    }
    if let Some(t) = TOKEN_SCRIPTS.get().and_then(|m| m.get(script)) {
        return Some(t.clone());
    }
    None
}

/// Token scripts loaded from Forge's `tokenscripts` folder (set once by the loader).
pub static TOKEN_SCRIPTS: std::sync::OnceLock<BTreeMap<String, TokenSpec>> =
    std::sync::OnceLock::new();

/// Convert a Forge token script into a token spec (rules text from its Oracle line or keywords).
pub fn token_from_script(text: &str) -> Option<TokenSpec> {
    let mut name = String::new();
    let mut types = String::new();
    let mut pt = None;
    let mut colors = String::new();
    let mut keywords = vec![];
    let mut oracle = String::new();
    let mut other_abilities = false;
    for l in text.lines() {
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        match k {
            "Name" => name = v.trim_end_matches(" Token").to_string(),
            "Types" => types = v.to_string(),
            "PT" => {
                pt = v
                    .split_once('/')
                    .map(|(a, b)| (a.parse::<i32>().ok(), b.parse::<i32>().ok()))
            }
            "Colors" => {
                for (w, c) in [
                    ("white", 'W'),
                    ("blue", 'U'),
                    ("black", 'B'),
                    ("red", 'R'),
                    ("green", 'G'),
                ] {
                    if v.contains(w) {
                        colors.push(c);
                    }
                }
            }
            "K" => match Keyword::parse(v) {
                Some(kw) => keywords.push(kw),
                None => other_abilities = true,
            },
            "Oracle" => oracle = v.replace("\\n", "\n"),
            "A" | "T" | "S" | "R" => other_abilities = true,
            _ => {}
        }
    }
    let words: Vec<&str> = types.split_whitespace().collect();
    let (main, subs): (Vec<&str>, Vec<&str>) = words
        .iter()
        .partition(|w| ctype(w).flatten().is_some() || **w == "Legendary" || **w == "Snow");
    let type_line = format!("Token {} — {}", main.join(" "), subs.join(" "));
    let text = if other_abilities {
        oracle
            .replace("this token", "~")
            .replace("This token", "~")
            .replace(&name, "~")
    } else {
        String::new()
    };
    Some(TokenSpec {
        name,
        power: pt.and_then(|p| p.0),
        toughness: pt.and_then(|p| p.1),
        type_line: type_line.trim_end_matches(" — ").to_string(),
        colors,
        keywords,
        text,
    })
}

/// Split a Forge cost into parts; spaces inside `<...>` belong to the part.
fn cost_parts(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut depth = 0;
    for ch in s.chars() {
        match ch {
            '<' => {
                depth += 1;
                cur.push(ch);
            }
            '>' => {
                depth -= 1;
                cur.push(ch);
            }
            ' ' if depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Copy exceptions from Clone parameters; `None` when an exception is not supported.
fn copy_mods(p: &BTreeMap<String, String>) -> Option<Option<CopyMods>> {
    let mut m = CopyMods::default();
    let mut any = false;
    if let Some(t) = p.get("AddTypes") {
        any = true;
        for w in t.split(" & ") {
            let w = w.trim();
            match ctype(w) {
                Some(Some(ct)) => m.types.push(ct),
                Some(None) => {}
                None if w == "Legendary" || w == "Snow" || w == "Basic" => {
                    fail(format!("copy exception: add supertype {w}"));
                    return None;
                }
                None => m.subtypes.push(w.to_string()),
            }
        }
    }
    if let Some(k) = p.get("AddKeywords") {
        any = true;
        for w in k.split(" & ") {
            match Keyword::parse(w.trim()) {
                Some(kw) => m.keywords.push(kw),
                None => {
                    fail(format!("copy exception: keyword {w}"));
                    return None;
                }
            }
        }
    }
    match (p.get("SetPower"), p.get("SetToughness")) {
        (None, None) => {}
        (Some(a), Some(b)) => {
            any = true;
            m.pt = Some((a.parse().ok()?, b.parse().ok()?));
        }
        _ => {
            fail("copy exception: power or toughness alone");
            return None;
        }
    }
    if p.get("NonLegendary").map(|s| s == "True").unwrap_or(false) {
        any = true;
        m.nonlegendary = true;
    }
    if let Some(n) = p.get("NewName") {
        any = true;
        m.name = Some(n.clone());
    }
    Some(any.then_some(m))
}

/// The non-mana parts of a spell's cost (mandatory additional costs). `None` = unsupported;
/// `Some(None)` = mana only.
fn spell_extra_cost(cs: &str, notes: &mut Vec<String>) -> Option<Option<AltCost>> {
    let mut ac = AltCost::default();
    let mut any = false;
    let (mut chose_perm, mut chose_card) = (false, false);
    for t in cs.split_whitespace() {
        let Some((kind, rest)) = t.split_once('<') else {
            continue;
        };
        let rest = rest.trim_end_matches('>');
        let mut it = rest.split('/');
        let n = it.next().and_then(|n| n.parse::<u32>().ok());
        let sel = |v: Option<&str>| -> Option<Selector> {
            match v {
                None | Some("Card") => Some(Selector::default()),
                Some(v) => valid(v),
            }
        };
        let Some(n) = n else {
            fail(format!("spell additional cost {kind}<X>"));
            return None;
        };
        any = true;
        match kind {
            "Sac" => {
                if ac.sacrifice.is_some() || n == 0 {
                    fail("spell additional cost Sac (several)");
                    return None;
                }
                ac.sacrifice = Some(Selector {
                    controller: Some(Who::You),
                    ..sel(it.next())?
                });
                ac.sacrifice_n = n;
                chose_perm = true;
            }
            "Discard" if n > 0 && it.clone().next() != Some("Hand") => {
                ac.discard = Some((n, sel(it.next())?));
                chose_card = true;
            }
            "PayLife" => ac.life = n,
            "DamageYou" => {
                ac.life = n;
                notes.push("damage dealt to you as a cost is modeled as paying life".into());
            }
            "Return" => {
                ac.return_to_hand = Some((
                    n,
                    Selector {
                        controller: Some(Who::You),
                        ..sel(it.next())?
                    },
                ));
                chose_perm = true;
            }
            "ExileFromGrave" => {
                ac.exile_from_graveyard = Some((n, sel(it.next())?));
                chose_card = true;
            }
            _ => {
                fail(format!("spell additional cost {kind}"));
                return None;
            }
        }
    }
    if !any {
        return Some(None);
    }
    if chose_perm {
        notes.push("the permanents paying the additional cost are chosen by a fixed rule (lowest mana value)".into());
    }
    if chose_card {
        notes.push(
            "the cards paying the additional cost are chosen by a fixed rule (lowest mana value)"
                .into(),
        );
    }
    ac.label = "additional cost".into();
    Some(Some(ac))
}

fn cost_def(s: &str) -> Option<CostDef> {
    let mut c = CostDef::default();
    let mut mana = vec![];
    let parts = cost_parts(s);
    for t in parts.iter().map(|x| x.as_str()) {
        if t == "T" {
            c.tap = true;
        } else if t == "Q" {
            c.untap_self = true;
        } else if t.starts_with("ExileFromGrave<1/CARDNAME") || t.starts_with("Exile<1/CARDNAME") {
            c.exile_self = true;
        } else if let Some(x) = t
            .strip_prefix("ExileFromGrave<")
            .and_then(|x| x.strip_suffix('>'))
        {
            let mut it = x.split('/');
            let n: u32 = it.next()?.parse().ok()?;
            let ty = it.next()?;
            c.exile_from_graveyard = Some((n, valid(ty)?));
        } else if let Some(x) = t
            .strip_prefix("SubCounter<")
            .and_then(|x| x.strip_suffix('>'))
            .filter(|x| !x.ends_with("/LOYALTY") && !x.ends_with("/P1P1"))
        {
            let mut it = x.split('/');
            let n: u32 = it.next()?.parse().ok()?;
            let kind = it.next()?;
            c.remove_counters = Some((kind.to_string(), n));
        } else if t.starts_with("Sac<1/CARDNAME") {
            c.sacrifice_self = true;
        } else if t.starts_with("Discard<1/CARDNAME") {
            c.discard_self = true;
        } else if let Some(n) = t.strip_prefix("PayLife<").and_then(|x| x.strip_suffix('>')) {
            c.pay_life = n.parse().ok()?;
        } else if let Some(n) = t
            .strip_prefix("PayEnergy<")
            .and_then(|x| x.strip_suffix('>'))
        {
            c.pay_energy = n.parse().ok()?;
        } else if let Some(x) = t
            .strip_prefix("AddCounter<")
            .and_then(|x| x.strip_suffix('>'))
            .filter(|x| x.ends_with("/LOYALTY"))
        {
            c.loyalty = Some(x.trim_end_matches("/LOYALTY").parse().ok()?);
        } else if let Some(x) = t
            .strip_prefix("SubCounter<")
            .and_then(|x| x.strip_suffix('>'))
            .filter(|x| x.ends_with("/LOYALTY"))
        {
            c.loyalty = Some(-x.trim_end_matches("/LOYALTY").parse::<i32>().ok()?);
        } else if let Some(x) = t
            .strip_prefix("SubCounter<")
            .and_then(|x| x.strip_suffix('>'))
            .filter(|x| x.ends_with("/P1P1"))
        {
            c.remove_plus_counters = x.trim_end_matches("/P1P1").parse().ok()?;
        } else if let Some(x) = t.strip_prefix("Sac<").and_then(|x| x.strip_suffix('>')) {
            let mut it = x.split('/');
            let n: u32 = it.next()?.parse().ok()?;
            let ty = it.next()?;
            c.sacrifice_other = Some((
                n,
                Selector {
                    controller: Some(Who::You),
                    ..valid(ty)?
                },
            ));
        } else if let Some(x) = t.strip_prefix("Discard<").and_then(|x| x.strip_suffix('>')) {
            let mut it = x.split('/');
            let n: u32 = it.next()?.parse().ok()?;
            let ty = it.next()?;
            if ty != "Card" {
                c.discard_filter = Some(valid(ty)?);
            }
            c.discard_cards = n;
        } else if let Some(x) = t
            .strip_prefix("tapXType<")
            .and_then(|x| x.strip_suffix('>'))
        {
            let (n, ty) = x.split_once('/')?;
            let ty = ty.split('/').next()?;
            c.tap_others = Some((
                n.parse().ok()?,
                Selector {
                    controller: Some(Who::You),
                    ..valid(ty)?
                },
            ));
        } else if t.chars().all(|ch| ch.is_ascii_digit())
            || ["W", "U", "B", "R", "G", "C", "X", "S"].contains(&t)
            || t.contains('/') && !t.contains('<')
        {
            mana.push(t);
        } else {
            fail(format!("cost {}", t.split('<').next().unwrap_or(t)));
            return None;
        }
    }
    if !mana.is_empty() {
        c.mana = Some(mana_cost(&mana.join(" "))?);
    }
    Some(c)
}

fn mana_ability(
    p: &BTreeMap<String, String>,
    face: &ForgeFace,
) -> Option<(ManaAbilityDef, Option<String>)> {
    known_or_fail(
        p,
        &[
            "Produced",
            "Amount",
            "IsPresent",
            "PresentCompare",
            "Activation",
            "RestrictValid",
        ],
    )?;
    let c = cost_def(p.get("Cost")?)?;
    let mut cond = condition(p, face)?;
    if let Some(a) = p.get("Activation") {
        if a == "Metalcraft" {
            cond = Some(Condition::Present {
                filter: Selector {
                    any_type: vec![CardType::Artifact],
                    controller: Some(Who::You),
                    ..Default::default()
                },
                min: 3,
                max: None,
            });
        } else {
            fail(format!("mana activation {a}"));
            return None;
        }
    }
    let input = match &c.mana {
        None => 0,
        Some(m)
            if c.tap
                && m.symbols
                    .iter()
                    .all(|s| matches!(s, mtg_cards::ManaSymbol::Generic(_))) =>
        {
            m.mana_value()
        }
        Some(_) => {
            fail("mana ability with colored input cost");
            return None;
        }
    };
    // "Sacrifice a creature: Add ...": the solver sacrifices one matching permanent.
    let sac_other = match &c.sacrifice_other {
        Some((1, sel)) if !c.tap && c.tap_others.is_none() && c.mana.is_none() => Some(sel.clone()),
        _ => None,
    };
    if c.discard_self
        || c.pay_energy > 0
        || (c.sacrifice_other.is_some() && sac_other.is_none())
        || c.loyalty.is_some()
        || c.discard_cards > 0
        || c.remove_plus_counters > 0
        || (c.tap_others.as_ref().map(|t| t.0 != 1).unwrap_or(false))
    {
        // The mana solver can only pay tap, life, self-sacrifice and tap-another costs.
        fail("mana ability with unsupported cost");
        return None;
    }
    let mut note = None;
    let mut life = c.pay_life;
    let mut side = vec![];
    let mut next = p.get("SubAbility").cloned();
    while let Some(sub) = next.take() {
        let sp = params(face.svars.get(&sub)?);
        let api = sp.get("DB").map(|s| s.as_str());
        let num = |k: &str| sp.get(k).map(|s| s.parse::<i32>().ok()).unwrap_or(Some(1));
        let only = |keys: &[&str]| {
            sp.keys().all(|k| {
                keys.contains(&k.as_str())
                    || IGNORED.contains(&k.as_str())
                    || k == "DB"
                    || k == "SubAbility"
            })
        };
        match api {
            Some("DealDamage")
                if sp.get("Defined").map(|s| s.as_str()) == Some("You")
                    && only(&["Defined", "NumDmg"]) =>
            {
                let d = num("NumDmg")? as u32;
                life += d;
                note = Some(format!("{d} damage to you modeled as paying {d} life"));
            }
            Some("GainLife")
                if matches!(sp.get("Defined").map(|s| s.as_str()), None | Some("You"))
                    && only(&["Defined", "LifeAmount"]) =>
            {
                side.push(crate::behavior::ManaSide::GainLife(num("LifeAmount")?));
            }
            Some("PutCounter")
                if matches!(sp.get("Defined").map(|s| s.as_str()), None | Some("Self"))
                    && only(&["Defined", "CounterType", "CounterNum"]) =>
            {
                side.push(crate::behavior::ManaSide::SelfCounters(
                    sp.get("CounterType")?.clone(),
                    num("CounterNum")?,
                ));
            }
            Some("Cleanup") => {}
            _ => {
                fail(format!("mana ability side effect {}", api.unwrap_or("?")));
                return None;
            }
        }
        next = sp.get("SubAbility").cloned();
    }
    let mut scale = None;
    let restricted = p.contains_key("RestrictValid");
    let amount: u32 = match p.get("Amount") {
        None => 1,
        Some(a) => match a.parse() {
            Ok(n) => n,
            Err(_) => {
                let sv = face.svars.get(a)?;
                if let Some(v) = sv.strip_prefix("Count$Valid ") {
                    scale = Some(crate::behavior::ManaScale::Count(valid(v)?));
                } else if let Some(k) = sv.strip_prefix("Count$CardCounters.") {
                    scale = Some(crate::behavior::ManaScale::CountersOnSelf(k.to_string()));
                } else {
                    fail(format!(
                        "mana amount {}",
                        sv.split([' ', '.']).next().unwrap_or(sv)
                    ));
                    return None;
                }
                1
            }
        },
    };
    let produced = p.get("Produced")?;
    let colors = ManaTypeSet::of(&ManaType::COLORS);
    let prod = if produced == "Any" {
        if amount == 1 {
            ManaProd::OneOf(colors)
        } else {
            ManaProd::AnyOneColor(amount)
        }
    } else if produced == "Chosen" && amount == 1 {
        ManaProd::ChosenColor
    } else if produced == "Combo ColorIdentity" && amount == 1 {
        ManaProd::CommanderIdentity
    } else if produced == "Combo Any" {
        if amount == 1 {
            ManaProd::OneOf(colors)
        } else {
            ManaProd::AnyCombination(amount)
        }
    } else if let Some(cs) = produced.strip_prefix("Combo ") {
        let chosen = cs.split_whitespace().any(|w| w == "Chosen");
        let v: Option<Vec<ManaType>> = cs
            .split_whitespace()
            .filter(|w| *w != "Chosen")
            .map(ManaType::from_letter)
            .collect();
        let set = ManaTypeSet::of(&v?);
        match (chosen, amount) {
            (true, 1) => ManaProd::OneOfOrChosen(set),
            (false, 1) => ManaProd::OneOf(set),
            (false, n) => ManaProd::CombinationOf(set, n),
            _ => {
                fail("mana: several units with a chosen color");
                return None;
            }
        }
    } else {
        let v: Option<Vec<ManaType>> = produced
            .split_whitespace()
            .map(ManaType::from_letter)
            .collect();
        let v = v?;
        let mut all = vec![];
        for _ in 0..amount {
            all.extend(v.iter().copied());
        }
        ManaProd::Fixed(all)
    };
    Some((
        ManaAbilityDef {
            tap: c.tap,
            life,
            prod,
            sacrifice: c.sacrifice_self,
            tap_others: c.tap_others,
            sacrifice_other: sac_other,
            side,
            input_generic: input,
            condition: cond,
            scale,
        },
        if restricted {
            Some(match note {
                Some(n) => format!("{n}; the spending restriction is not enforced"),
                None => "the spending restriction on this mana is not enforced".to_string(),
            })
        } else {
            note
        },
    ))
}

fn face_svar_is_xpaid(svars: &BTreeMap<String, String>, k: &str) -> bool {
    svars.get(k).map(|v| v == "Count$xPaid").unwrap_or(false)
}

fn keyword_line(
    v: &str,
    fd: &mut FaceDef,
    fd_svars: &BTreeMap<String, String>,
) -> Option<LineStatus> {
    if let Some(k) = Keyword::parse(v) {
        fd.keywords.insert(k);
        return Some(LineStatus::Implemented);
    }
    let (head, arg) = v.split_once(':').unwrap_or((v, ""));
    match head {
        "Equip" => {
            fd.activated.push(ActivatedDef::Equip {
                cost: mana_cost(arg)?,
            });
        }
        "TypeCycling" => {
            let mut it = arg.splitn(2, ':');
            let ty = it.next()?;
            let cost = mana_cost(it.next()?)?;
            let filter = match ty {
                "Basic" => Selector {
                    any_type: vec![CardType::Land],
                    basic: true,
                    ..Default::default()
                },
                "Land" => Selector {
                    any_type: vec![CardType::Land],
                    ..Default::default()
                },
                t if is_subtype(t) => Selector {
                    subtypes: vec![t.to_string()],
                    ..Default::default()
                },
                _ => {
                    fail(format!("typecycling {ty}"));
                    return None;
                }
            };
            fd.activated.push(ActivatedDef::Ability(AbilityDef {
                cost: CostDef {
                    mana: Some(cost),
                    discard_self: true,
                    ..Default::default()
                },
                sorcery_speed: false,
                zone: AbilityZone::Hand,
                targets: vec![],
                effects: vec![Effect::Search {
                    filter,
                    n: 1,
                    to: SearchDest::Hand,
                    who: PlayerRef::You,
                }],
                text: format!("{ty}cycling"),
            }));
        }
        "Echo" => fd.triggers.push(TriggerDef {
            condition: None,
            event: TriggerEvent::UpkeepYours,
            targets: vec![],
            effects: vec![Effect::Echo {
                cost: mana_cost(arg)?,
            }],
            text: format!("Echo {arg}"),
            modes: vec![],
            once_per_turn: false,
        }),
        "Unearth" => {
            // Return from the graveyard with haste; exile it at the next end step.
            fd.activated.push(ActivatedDef::Ability(AbilityDef {
                cost: CostDef {
                    mana: Some(mana_cost(arg)?),
                    ..Default::default()
                },
                sorcery_speed: true,
                zone: AbilityZone::Graveyard,
                targets: vec![],
                effects: vec![
                    Effect::ReturnToBattlefield {
                        what: ObjRef::SelfCard,
                        tapped: false,
                    },
                    Effect::Pump {
                        what: ObjRef::Previous,
                        power: 0,
                        toughness: 0,
                        keywords: vec![Keyword::Haste],
                    },
                    Effect::AtEndStep {
                        what: ObjRef::Previous,
                        exile: true,
                    },
                ],
                text: format!("Unearth {arg}"),
            }));
            return Some(LineStatus::Approximated(
                "unearth: if it would leave the battlefield another way, it is not exiled instead"
                    .into(),
            ));
        }
        "Cycling" => {
            fd.activated.push(ActivatedDef::Ability(AbilityDef {
                cost: CostDef {
                    mana: Some(mana_cost(arg)?),
                    discard_self: true,
                    ..Default::default()
                },
                sorcery_speed: false,
                zone: AbilityZone::Hand,
                targets: vec![],
                effects: vec![Effect::Draw {
                    who: PlayerRef::You,
                    n: Amount::N(1),
                }],
                text: format!("Cycling {arg}"),
            }));
        }
        "Affinity" => {
            let per = Selector {
                controller: Some(Who::You),
                ..valid(arg)?
            };
            fd.cost_reductions.push(CostReduction {
                filter: Selector::default(),
                generic: 1,
                per: Some(per),
                self_only: true,
                amount: None,
                condition: None,
            });
        }
        "etbCounter" => {
            // etbCounter:TYPE:AMOUNT[:condition:description]
            let mut it = arg.split(':');
            let kind = it.next()?.to_string();
            let amt = it.next().unwrap_or("1");
            if let Some(cond) = it.next() {
                if !cond.trim().is_empty() && cond.trim() != "no Condition" {
                    fail(format!("etbCounter condition {cond}"));
                    return None;
                }
            }
            let (n, x) = match amt {
                "X" if face_svar_is_xpaid(fd_svars, "X") => (0, true),
                _ => match amt.parse::<i32>() {
                    Ok(n) => (n, false),
                    Err(_) => {
                        kw::etb_counter_amount(&kind, amt, fd, fd_svars)?;
                        return Some(LineStatus::Implemented);
                    }
                },
            };
            if kind == "P1P1" && !x {
                fd.etb_plus_counters += n;
            } else {
                fd.etb_counters.push((kind, n, x));
            }
        }
        "Convoke" => fd.convoke = true,
        "Extort" => fd.triggers.push(TriggerDef {
            condition: None,
            event: TriggerEvent::YouCast(Selector::default()),
            targets: vec![],
            effects: vec![Effect::PayThen {
                cost: mana_cost("W/B")?,
                effects: vec![
                    Effect::LoseLife {
                        who: PlayerRef::EachOpponent,
                        n: Amount::N(1),
                    },
                    Effect::GainLife {
                        who: PlayerRef::You,
                        n: Amount::Opponents,
                    },
                ],
            }],
            text: "Extort".into(),
            modes: vec![],
            once_per_turn: false,
        }),
        "Enchant" => {
            let mut f = Filter::default();
            // "Enchant:<Valid>:<description>".
            let raw = arg
                .trim()
                .split(':')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let arg = raw.replace(".YouCtrl", " you control").to_lowercase();
            let simple = matches!(
                arg.as_str(),
                "creature"
                    | "land"
                    | "artifact"
                    | "enchantment"
                    | "permanent"
                    | "creature you control"
            );
            if !simple {
                if raw == "Player" || raw == "Opponent" || raw.contains("inZone") {
                    return None;
                }
                f.sel = Some(valid(&raw)?);
                fd.enchant = Some(f);
                return Some(LineStatus::Implemented);
            }
            match arg.as_str() {
                "creature" => f.types.push(CardType::Creature),
                "land" => f.types.push(CardType::Land),
                "artifact" => f.types.push(CardType::Artifact),
                "enchantment" => f.types.push(CardType::Enchantment),
                "permanent" => {}
                "creature you control" => {
                    f.types.push(CardType::Creature);
                    f.you_control = true;
                }
                _ => return None,
            }
            fd.enchant = Some(f);
        }
        "Prowess" => fd.triggers.push(TriggerDef {
            condition: None,
            event: TriggerEvent::YouCast(Selector {
                not_types: vec![CardType::Creature],
                ..Default::default()
            }),
            targets: vec![],
            effects: vec![Effect::Pump {
                what: ObjRef::This,
                power: 1,
                toughness: 1,
                keywords: vec![],
            }],
            text: "Prowess".into(),
            modes: vec![],
            once_per_turn: false,
        }),
        "Ward" => return Some(LineStatus::Approximated("ward is not enforced".into())),
        "Daybound" => fd.kx.daybound = true,
        "Start your engines" => fd.kx.start_engines = true,
        "Saddle" => {
            let n: u32 = arg.trim().parse().ok().or_else(|| {
                fail("saddle (variable)");
                None
            })?;
            fd.activated.push(ActivatedDef::Ability(AbilityDef {
                cost: CostDef {
                    crew: Some(n),
                    ..Default::default()
                },
                sorcery_speed: true,
                zone: AbilityZone::Battlefield,
                targets: vec![],
                effects: vec![Effect::Saddle { what: ObjRef::This }],
                text: format!("Saddle {n}"),
            }));
        }
        "Nightbound" => fd.kx.nightbound = true,
        "Multikicker" => {
            // Paid up to three times (each a separate alternative total cost).
            let Some(k) = mana_cost(arg).filter(|_| !arg.contains('<') && !arg.contains(':'))
            else {
                fail("multikicker with non-mana cost");
                return None;
            };
            let mut total = fd.mana_cost.clone();
            for times in 1..=3u32 {
                total = total.plus(&k);
                fd.alt_costs.push(AltCost {
                    cost: total.clone(),
                    label: "kicker".into(),
                    times,
                    ..Default::default()
                });
            }
            return Some(LineStatus::Approximated(
                "multikicker is paid at most three times".into(),
            ));
        }
        "Level up" => {
            fd.activated.push(ActivatedDef::Ability(AbilityDef {
                cost: CostDef {
                    mana: Some(mana_cost(arg)?),
                    ..Default::default()
                },
                sorcery_speed: true,
                zone: AbilityZone::Battlefield,
                targets: vec![],
                effects: vec![Effect::AddNamedCounters {
                    what: ObjRef::This,
                    counter: "level".into(),
                    n: Amount::N(1),
                }],
                text: format!("Level up {arg}"),
            }));
        }
        "Kicker" => {
            // Kicker: an optional additional cost, modeled as an alternative total cost.
            let Some(k) = mana_cost(arg).filter(|_| !arg.contains('<') && !arg.contains(':'))
            else {
                fail("kicker with non-mana or several costs");
                return None;
            };
            fd.alt_costs.push(AltCost {
                cost: fd.mana_cost.plus(&k),
                condition: None,
                spell: None,
                label: "kicker".into(),
                ..Default::default()
            });
        }
        "Overload" => {
            let c = mana_cost(arg)?;
            fd.alt_costs.push(AltCost {
                cost: c,
                condition: None,
                spell: None,
                label: "overload".into(),
                ..Default::default()
            });
            return Some(LineStatus::Implemented);
        }
        // Madness (CR 702.35): discarded into exile, then it may be cast for its madness cost.
        "Madness" => {
            let Some(c) = mana_cost(arg).filter(|_| !arg.contains('<')) else {
                fail("madness with a non-mana cost");
                return None;
            };
            fd.madness = Some(c.clone());
            fd.alt_costs.push(AltCost {
                cost: c,
                condition: None,
                spell: None,
                label: "madness".into(),
                ..Default::default()
            });
            return Some(LineStatus::Approximated(
                "madness: the card may be cast until its owner next passes priority (not only as the madness trigger resolves)".into(),
            ));
        }
        "Flashback" => {
            let c = mana_cost(arg).filter(|_| !arg.contains('<'));
            match c {
                Some(c) => fd.flashback = Some(c),
                None => {
                    fail("flashback with non-mana cost");
                    return None;
                }
            }
        }
        "ETBReplacement" if arg.starts_with("Copy:") => {
            // "You may have this enter as a copy of ...": a plain Clone with Choices only.
            let name = arg.split(':').nth(1).unwrap_or("");
            let sv = params(fd_svars.get(name)?);
            let extra = sv.keys().any(|k| {
                ![
                    "DB",
                    "Choices",
                    "SpellDescription",
                    "StackDescription",
                    "ChoiceTitle",
                    "AddTypes",
                    "AddKeywords",
                    "SetPower",
                    "SetToughness",
                    "NonLegendary",
                    "NewName",
                ]
                .contains(&k.as_str())
            });
            let ignored: Vec<String> = vec![];
            if sv.get("DB").map(|s| s != "Clone").unwrap_or(true) || extra {
                fail("clone variant");
                return None;
            }
            fd.etb_clone_mods = copy_mods(&sv)?;
            fd.etb_clone = Some(valid(
                sv.get("Choices")
                    .map(|s| s.as_str())
                    .unwrap_or("Creature.Other"),
            )?);
            let mut note = "the copied permanent is chosen by a fixed rule: the highest mana value"
                .to_string();
            if !ignored.is_empty() {
                note.push_str(&format!("; the copy does not gain {}", ignored.join(", ")));
            }
            return Some(LineStatus::Approximated(note));
        }
        "ETBReplacement" => {
            let what = match arg {
                "Other:ChooseCT" => "type",
                "Other:ChooseColor" => "color",
                _ => {
                    fail(format!(
                        "ETBReplacement {}",
                        arg.split(':').nth(1).unwrap_or(arg)
                    ));
                    return None;
                }
            };
            // The choice SVar must be the plain one (creature type / any color).
            let sv = params(fd_svars.get(arg.split(':').nth(1).unwrap_or(""))?);
            let ok = match what {
                "type" => {
                    sv.get("DB").map(|s| s == "ChooseType").unwrap_or(false)
                        && sv.get("Type").map(|s| s == "Creature").unwrap_or(false)
                        && sv.get("SubAbility").is_none()
                }
                _ => {
                    sv.get("DB").map(|s| s == "ChooseColor").unwrap_or(false)
                        && sv.get("SubAbility").is_none()
                        && !sv.contains_key("Choices")
                }
            };
            if !ok {
                fail("ETBReplacement choice variant");
                return None;
            }
            fd.etb_choose = Some(what.into());
            return Some(LineStatus::Approximated(format!(
                "the {} is chosen by a fixed rule: the most common one among your cards",
                if what == "type" {
                    "creature type"
                } else {
                    "color"
                }
            )));
        }
        "Chapter" => {
            // Chapter:N:svar1,svar2,... (one SVar per chapter; a chapter can repeat an SVar).
            let (n, list) = arg.split_once(':')?;
            let n: u8 = n.parse().ok()?;
            let names: Vec<&str> = list.split(',').collect();
            if names.len() != n as usize {
                fail("chapter list length");
                return None;
            }
            for (i, name) in names.iter().enumerate() {
                let body = fd_svars.get(name.trim())?;
                let mut tx = Tx {
                    face: &ForgeFace {
                        name: String::new(),
                        lines: vec![],
                        svars: fd_svars.clone(),
                    },
                    targets: vec![],
                    notes: vec![],
                    multi: 0,
                    multi_min: 0,
                    multi_x: false,
                    parent_target: None,
                    roll_svar: None,
                    approx: false,
                    remembered: false,
                    iter_player: false,
                    self_trigger: false,
                    cast_trigger: false,
                    chosen_zone: None,
                    block_trigger: false,
                    blocker_self: false,
                    peeked_one: false,
                    remembered_target: false,
                };
                let effects = tx.effects(body, 0)?;
                if !tx.notes.is_empty() || tx.approx {
                    fail("approximated chapter");
                    return None;
                }
                fd.triggers.push(TriggerDef {
                    condition: None,
                    event: TriggerEvent::Chapter(i as u8 + 1),
                    targets: tx.targets,
                    effects,
                    text: format!("Chapter {}", i + 1),
                    modes: vec![],
                    once_per_turn: false,
                });
            }
            fd.saga_chapters = n;
        }
        "Station" => {
            // "Tap another untapped creature you control: put charge counters equal to its
            // power on this. Station only as a sorcery."
            fd.activated.push(ActivatedDef::Ability(AbilityDef {
                cost: CostDef {
                    station: true,
                    ..Default::default()
                },
                sorcery_speed: true,
                zone: AbilityZone::Battlefield,
                targets: vec![],
                effects: vec![Effect::AddNamedCounters {
                    what: ObjRef::This,
                    counter: "charge".into(),
                    n: Amount::EventAmount,
                }],
                text: "Station".into(),
            }));
            return Some(LineStatus::Approximated(
                "station: the tapped creature is chosen by a fixed rule (greatest power)".into(),
            ));
        }
        "Crew" => {
            let n: u32 = match arg.split(':').next().unwrap_or("").parse() {
                Ok(n) => n,
                Err(_) => {
                    fail("crew (variable)");
                    return None;
                }
            };
            fd.activated.push(ActivatedDef::Ability(AbilityDef {
                cost: CostDef {
                    crew: Some(n),
                    ..Default::default()
                },
                sorcery_speed: false,
                zone: AbilityZone::Battlefield,
                targets: vec![],
                effects: vec![Effect::Animate {
                    what: ObjRef::This,
                    power: None,
                    toughness: None,
                    types: vec![CardType::Artifact, CardType::Creature],
                    subtypes: vec![],
                    replace_subtypes: false,
                    keywords: vec![],
                    colors: None,
                    until_eot: true,
                }],
                text: format!("Crew {n}"),
            }));
        }
        "Partner"
        | "Partner with"
        | "Choose a Background"
        | "Friends forever"
        | "Doctor's companion"
        | "Devoid"
        | "Companion" => {}
        "CARDNAME can't block." => fd.keywords.insert(Keyword::CantBlock),
        "CARDNAME can't be blocked." => fd.keywords.insert(Keyword::CantBeBlocked),
        "CARDNAME attacks each combat if able." => fd.must_attack = true,
        "CARDNAME doesn't untap during your untap step." => {
            fd.keywords.insert(Keyword::DoesntUntap)
        }
        "CARDNAME enters tapped." | "CARDNAME enters the battlefield tapped." => {
            fd.enters_tapped = true
        }
        "Morph" | "Megamorph" | "Disguise" => return kw::morph(head, arg, fd),
        "MayEffectFromOpeningHand" => return kw::opening_hand(arg, fd, fd_svars),
        "Cumulative upkeep" => return kw::cumulative_upkeep(arg, fd),
        "Protection" | "Protection from each color" | "Protection from everything" => {
            return kw::protection(head, arg, fd)
        }
        _ => {
            fail(format!("keyword {head}"));
            return None;
        }
    }
    Some(LineStatus::Implemented)
}

/// Translate IsPresent / CheckSVar / Condition parameters into a condition.
/// A Forge comparison ("GE3", default "GE1") as an inclusive range.
fn cmp_range(s: Option<&String>) -> Option<(u32, Option<u32>)> {
    let s = s.map(|x| x.as_str()).unwrap_or("GE1");
    if s.len() < 3 {
        return None;
    }
    let (op, n) = s.split_at(2);
    let n: u32 = n.parse().ok()?;
    Some(match op {
        "GE" => (n, None),
        "EQ" => (n, Some(n)),
        "LE" => (0, Some(n)),
        "LT" => (0, Some(n.checked_sub(1)?)),
        "GT" => (n + 1, None),
        _ => return None,
    })
}

fn condition(p: &BTreeMap<String, String>, face: &ForgeFace) -> Option<Option<Condition>> {
    // Several restrictions at once: each translated separately, all must hold.
    let groups: [&[&str]; 3] = [
        &[
            "IsPresent",
            "PresentCompare",
            "PresentDefined",
            "PresentZone",
            "PresentPlayer",
        ],
        &["CheckSVar", "SVarCompare"],
        &["Condition"],
    ];
    let present: Vec<&[&str]> = groups
        .iter()
        .copied()
        .filter(|g| p.contains_key(g[0]))
        .collect();
    if present.len() > 1 {
        let mut all = vec![];
        for g in present {
            let q: BTreeMap<String, String> = p
                .iter()
                .filter(|(k, _)| g.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            if let Some(c) = condition_one(&q, face)? {
                all.push(c);
            }
        }
        return Some(Some(Condition::All(all)));
    }
    condition_one(p, face)
}

fn condition_one(p: &BTreeMap<String, String>, face: &ForgeFace) -> Option<Option<Condition>> {
    let cmp = cmp_range;
    if let (Some(ip), Some("Self")) = (
        p.get("IsPresent"),
        p.get("PresentDefined").map(|s| s.as_str()),
    ) {
        // "If this permanent is tapped ...".
        let mut sel = valid(ip.trim_start_matches("Card.Self+"))?;
        sel.self_only = true;
        let (min, max) = cmp(p.get("PresentCompare"))?;
        return Some(Some(Condition::Present {
            filter: sel,
            min,
            max,
        }));
    }
    if let (Some(ip), Some(z)) = (p.get("IsPresent"), p.get("PresentZone")) {
        match z.as_str() {
            "Battlefield" if ip == "Card.StrictlySelf" => return Some(None),
            "Hand" | "Graveyard" if !p.contains_key("PresentPlayer") => {
                // "If you have no cards in hand", "seven or more creature cards in your graveyard".
                let (min, max) = cmp(p.get("PresentCompare"))?;
                let mut sel = valid(ip)?;
                if sel.controller.is_none() {
                    sel.controller = Some(Who::You);
                }
                return Some(Some(Condition::AmountIn {
                    amount: Amount::CountZone {
                        zone: z.to_lowercase(),
                        filter: sel,
                    },
                    min,
                    max,
                }));
            }
            _ => {}
        }
    }
    if let Some(ip) = p.get("IsPresent") {
        if p.contains_key("PresentZone") || p.contains_key("PresentPlayer") {
            fail("condition PresentZone");
            return None;
        }
        let mut sel = valid(ip)?;
        if sel.controller.is_none() {
            // Forge IsPresent without YouCtrl counts all permanents.
        }
        if ip.contains("StrictlySelf") || ip == "Card.Self" {
            fail("condition self");
            return None;
        }
        sel.other = sel.other || ip.contains("Other");
        let (min, max) = cmp(p.get("PresentCompare"))?;
        return Some(Some(Condition::Present {
            filter: sel,
            min,
            max,
        }));
    }
    if let Some(sv) = p.get("CheckSVar") {
        let body = face.svars.get(sv)?;
        let (min, max) = cmp(p.get("SVarCompare"))?;
        if let Some(v) = body.strip_prefix("Count$Valid ") {
            return Some(Some(Condition::Present {
                filter: valid(v)?,
                min,
                max,
            }));
        }
        let amount = svar_amount(body)?;
        if amount == Amount::X {
            fail("condition on X");
            return None;
        }
        return Some(Some(Condition::AmountIn { amount, min, max }));
    }
    if let Some(c) = p.get("Condition") {
        if c == "PlayerTurn" {
            return Some(Some(Condition::YourTurn));
        }
        if c == "NotPlayerTurn" {
            return Some(Some(Condition::NotYourTurn));
        }
        if c == "Delirium" || c == "Metalcraft" || c == "Hellbent" {
            let amount = match c.as_str() {
                "Delirium" => Amount::GraveyardCardTypes,
                "Metalcraft" => Amount::Count(Selector {
                    any_type: vec![CardType::Artifact],
                    controller: Some(Who::You),
                    ..Default::default()
                }),
                _ => Amount::CountZone {
                    zone: "hand".into(),
                    filter: Selector {
                        controller: Some(Who::You),
                        ..Default::default()
                    },
                },
            };
            let (min, max) = match c.as_str() {
                "Delirium" => (4, None),
                "Metalcraft" => (3, None),
                _ => (0, Some(0)),
            };
            return Some(Some(Condition::AmountIn { amount, min, max }));
        }
        if c == "MaxSpeed" {
            return Some(Some(Condition::MaxSpeed));
        }
        if c == "Threshold" {
            // Seven or more cards in your graveyard.
            return Some(Some(Condition::AmountIn {
                amount: Amount::CountZone {
                    zone: "graveyard".into(),
                    filter: Selector {
                        controller: Some(Who::You),
                        ..Default::default()
                    },
                },
                min: 7,
                max: None,
            }));
        }
        fail(format!("condition {c}"));
        return None;
    }
    Some(None)
}

fn trigger_event(p: &BTreeMap<String, String>) -> Option<TriggerEvent> {
    let mode = p.get("Mode")?.as_str();
    let vc = p.get("ValidCard").map(|s| s.as_str());
    Some(match mode {
        "ChangesZone" => {
            let o = p.get("Origin").map(|s| s.as_str()).unwrap_or("Any");
            let d = p.get("Destination")?.as_str();
            match (o, d, vc?) {
                (
                    "Battlefield",
                    "Graveyard",
                    "Card.EquippedBy"
                    | "Card.AttachedBy"
                    | "Creature.EquippedBy"
                    | "Creature.EnchantedBy"
                    | "Card.EnchantedBy",
                ) => TriggerEvent::AttachedDies,
                (_, "Battlefield", "Card.Self" | "Creature.Self") => TriggerEvent::EntersSelf,
                (
                    _,
                    "Battlefield",
                    "Card.Self+wasCast" | "Card.Self+wasCastByYou" | "Creature.Self+wasCast",
                ) => TriggerEvent::EntersSelf,
                (
                    "Battlefield",
                    "Graveyard",
                    "Card.Self" | "Card.Self+Creature" | "Creature.Self",
                ) => TriggerEvent::DiesSelf,
                ("Battlefield", "Graveyard", v) => {
                    TriggerEvent::Dies(lki_free(valid(v).filter(|s| s.or.is_empty())?)?)
                }
                (_, "Battlefield", v) => {
                    let s = valid(v)?;
                    if s.any_type == vec![CardType::Land]
                        && s.controller == Some(Who::You)
                        && !s.other
                        && s.subtypes.is_empty()
                    {
                        TriggerEvent::LandfallYours
                    } else {
                        TriggerEvent::Enters(s)
                    }
                }
                ("Battlefield", d, v) if d != "Battlefield" => {
                    let to = match d {
                        "Any" => None,
                        "Exile" | "Hand" | "Library" | "Graveyard" => Some(d.to_lowercase()),
                        _ => {
                            fail(format!("trigger leaves to {d}"));
                            return None;
                        }
                    };
                    if matches!(v, "Card.Self" | "Creature.Self" | "Permanent.Self") {
                        TriggerEvent::LeavesSelf(to)
                    } else {
                        TriggerEvent::Leaves {
                            filter: lki_free(valid(v)?)?,
                            to,
                        }
                    }
                }
                (o, d, v) => {
                    fail(format!(
                        "trigger ChangesZone {o}->{d} {}",
                        v.split('.').next().unwrap_or(v)
                    ));
                    return None;
                }
            }
        }
        "ChangesZoneAll" if p.get("ActivationLimit").map(|s| s == "1").unwrap_or(false) => {
            let vcs = p.get("ValidCards")?;
            match (
                p.get("Origin").map(|s| s.as_str()).unwrap_or("Any"),
                p.get("Destination")?.as_str(),
            ) {
                (_, "Battlefield") => TriggerEvent::Enters(valid(vcs)?),
                ("Battlefield", "Graveyard") => {
                    TriggerEvent::Dies(lki_free(valid(vcs).filter(|s| s.or.is_empty())?)?)
                }
                (o, d) => {
                    fail(format!("trigger ChangesZoneAll {o}->{d}"));
                    return None;
                }
            }
        }
        "SpellCast"
            if p.get("TargetsValid")
                .map(|s| s == "Card.Self")
                .unwrap_or(false)
                && p.get("ValidActivatingPlayer")
                    .map(|s| s == "You")
                    .unwrap_or(false) =>
        {
            TriggerEvent::YouCastTargetingSelf(valid(vc.unwrap_or("Card"))?)
        }
        "Cycled" if vc == Some("Card.Self") => TriggerEvent::CycledSelf,
        "BecomeMonstrous" if vc.map(|v| v == "Card.Self").unwrap_or(true) => {
            TriggerEvent::MonstrousSelf
        }
        "TurnFaceUp" => kw::turned_face_up(vc?)?,
        "Transformed" => match kw::turned_face_up(vc?)? {
            TriggerEvent::Kw(crate::kwext::KwTrigger::TurnedFaceUp(s)) => {
                TriggerEvent::Kw(crate::kwext::KwTrigger::Transformed(s))
            }
            e => e,
        },
        "Taps" if vc == Some("Card.Self") => TriggerEvent::BecomesTappedSelf,
        "BecomesTarget"
            if p.get("ValidTarget")
                .map(|t| t == "Card.Self")
                .unwrap_or(false) =>
        {
            let (by, spells_only) = match p.get("ValidSource").map(|s| s.as_str()) {
                None | Some("Card") | Some("SpellAbility") => (None, false),
                Some("Spell") => (None, true),
                Some("SpellAbility.YouCtrl") => (Some(Who::You), false),
                Some("SpellAbility.OppCtrl") => (Some(Who::Opponents), false),
                Some("Spell.YouCtrl") => (Some(Who::You), true),
                Some("Spell.OppCtrl") => (Some(Who::Opponents), true),
                Some(o) => {
                    fail(format!("BecomesTarget source {o}"));
                    return None;
                }
            };
            TriggerEvent::BecomesTargetSelf { by, spells_only }
        }
        "AttackerBlockedByCreature" => TriggerEvent::BlockPair {
            attacker: valid(vc.unwrap_or("Creature"))?,
            blocker: valid(
                p.get("ValidBlocker")
                    .map(|s| s.as_str())
                    .unwrap_or("Creature"),
            )?,
        },
        "SpellCast" | "SpellCastOrCopy" => match p.get("ValidActivatingPlayer").map(|s| s.as_str())
        {
            Some("You") => TriggerEvent::YouCast(valid(vc.unwrap_or("Card"))?),
            Some("Opponent") | Some("Player.Opponent") => {
                TriggerEvent::OpponentCasts(valid(vc.unwrap_or("Card"))?)
            }
            None | Some("Player") => TriggerEvent::AnyCast(valid(vc.unwrap_or("Card"))?),
            other => {
                fail(format!("SpellCast by {}", other.unwrap_or("anyone")));
                return None;
            }
        },
        "Drawn" if vc == Some("Card.OppOwn") => TriggerEvent::OpponentDraws,
        "Attacks"
            if matches!(
                vc,
                Some("Card.EquippedBy")
                    | Some("Card.AttachedBy")
                    | Some("Creature.EquippedBy")
                    | Some("Creature.EnchantedBy")
                    | Some("Card.EnchantedBy")
            ) =>
        {
            TriggerEvent::AttachedAttacks
        }
        "DamageDone"
            if matches!(
                p.get("ValidSource").map(|s| s.as_str()),
                Some("Creature.EquippedBy")
                    | Some("Card.EquippedBy")
                    | Some("Creature.EnchantedBy")
                    | Some("Card.AttachedBy")
                    | Some("Creature.AttachedBy")
            ) && matches!(
                p.get("ValidTarget").map(|s| s.as_str()),
                Some("Player") | Some("Opponent")
            ) && p.get("CombatDamage").map(|s| s.as_str()) == Some("True") =>
        {
            TriggerEvent::AttachedCombatDamageToPlayer
        }
        "Attacks" if vc == Some("Card.Self") || vc == Some("Creature.Self") => {
            TriggerEvent::AttacksSelf
        }
        "AttackerBlocked" if vc == Some("Card.Self") => TriggerEvent::BlockedSelf,
        "Blocks" if vc == Some("Card.Self") || vc == Some("Creature.Self") => {
            TriggerEvent::BlocksSelf
        }
        "Attacks" if vc.map(|v| v.ends_with("YouCtrl")).unwrap_or(false) => {
            TriggerEvent::Attacks(valid(vc?)?)
        }
        "LifeGained" if p.get("ValidPlayer").map(|s| s.as_str()) == Some("You") => {
            TriggerEvent::YouGainLife
        }
        "Drawn" if vc == Some("Card.YouCtrl") => match p.get("Number") {
            None => TriggerEvent::YouDraw(None),
            Some(n) => TriggerEvent::YouDraw(Some(n.parse().ok()?)),
        },
        "Phase"
            if p.get("Phase").map(|s| s.as_str()) == Some("End of Turn")
                && !p.contains_key("ValidPlayer") =>
        {
            TriggerEvent::EndStepEach
        }
        "Phase"
            if p.get("Phase").map(|s| s.as_str()) == Some("Main1")
                && p.get("ValidPlayer").map(|s| s.as_str()) == Some("You") =>
        {
            TriggerEvent::PrecombatMainYours
        }
        "DamageDone"
            if p.get("ValidSource").map(|s| s.as_str()) == Some("Card.Self")
                && matches!(
                    p.get("ValidTarget").map(|s| s.as_str()),
                    Some("Player") | Some("Opponent")
                )
                && p.get("CombatDamage").map(|s| s.as_str()) == Some("True") =>
        {
            TriggerEvent::CombatDamageToPlayerSelf
        }
        "DamageDone"
            if p.get("ValidSource").map(|s| s.as_str()) == Some("Card.Self")
                && p.get("CombatDamage").map(|s| s.as_str()) == Some("True")
                && p.get("ValidTarget")
                    .map(|t| t.contains(',') || t.starts_with("Creature"))
                    .unwrap_or(false) =>
        {
            let mut to_player = false;
            let mut objs = vec![];
            for part in p.get("ValidTarget")?.split(',') {
                match part {
                    "Player" | "Opponent" => to_player = true,
                    o => objs.push(o),
                }
            }
            let to_objects = if objs.is_empty() {
                None
            } else {
                Some(valid(&objs.join(","))?)
            };
            TriggerEvent::CombatDamageSelfTo {
                to_player,
                to_objects,
            }
        }
        "DamageDone"
            if p.get("ValidSource").map(|s| s.as_str()) == Some("Card.Self")
                && matches!(
                    p.get("ValidTarget").map(|s| s.as_str()),
                    Some("Player") | Some("Opponent")
                )
                && !p.contains_key("CombatDamage") =>
        {
            TriggerEvent::DamageToPlayerSelfAny
        }
        "DamageDoneOnce"
            if p.get("CombatDamage").map(|s| s.as_str()) == Some("True")
                && matches!(
                    p.get("ValidTarget").map(|s| s.as_str()),
                    Some("Player") | Some("Opponent")
                )
                && p.get("ValidSource")
                    .map(|v| v.ends_with("YouCtrl"))
                    .unwrap_or(false) =>
        {
            TriggerEvent::CombatDamageOnce(valid(p.get("ValidSource")?)?)
        }
        "DamageDone"
            if matches!(
                p.get("ValidTarget").map(|s| s.as_str()),
                Some("Player") | Some("Opponent")
            ) && p.get("CombatDamage").map(|s| s.as_str()) == Some("True")
                && p.get("ValidSource")
                    .map(|v| v.ends_with("YouCtrl"))
                    .unwrap_or(false) =>
        {
            TriggerEvent::CombatDamageToPlayer(valid(p.get("ValidSource")?)?)
        }
        "DamageDone" | "DamageDoneOnce" => {
            // General form: matching source deals damage to matching recipients.
            let (source, source_attached) = match p.get("ValidSource").map(|s| s.as_str()) {
                None | Some("Card") => (None, false),
                Some("Card.AttachedBy")
                | Some("Creature.AttachedBy")
                | Some("Creature.EquippedBy")
                | Some("Card.EquippedBy")
                | Some("Creature.EnchantedBy")
                | Some("Card.EnchantedBy") => (None, true),
                Some(v) => (Some(valid(v)?), false),
            };
            let mut to_players: Option<Option<Who>> = None;
            let mut objs = vec![];
            for part in p
                .get("ValidTarget")
                .map(|s| s.as_str())
                .unwrap_or("Any")
                .split(',')
            {
                match part {
                    "Player" | "Any" => {
                        to_players = Some(None);
                        if part == "Any" {
                            objs.push("Permanent");
                        }
                    }
                    "You" => to_players = Some(Some(Who::You)),
                    "Opponent" | "Player.Opponent" => to_players = Some(Some(Who::Opponents)),
                    o => objs.push(o),
                }
            }
            let to_objects = if objs.is_empty() {
                None
            } else {
                Some(valid(&objs.join(","))?)
            };
            TriggerEvent::Damage {
                source,
                source_attached,
                to_players,
                to_objects,
                combat: p.get("CombatDamage").map(|s| s == "True"),
            }
        }
        "Phase"
            if p.get("Phase").map(|s| s.as_str()) == Some("Upkeep")
                && p.get("ValidPlayer").map(|s| s == "Player").unwrap_or(true) =>
        {
            TriggerEvent::UpkeepEach
        }
        "Phase"
            if p.get("Phase").map(|s| s.as_str()) == Some("BeginCombat")
                && p.get("ValidPlayer").map(|s| s.as_str()) == Some("You") =>
        {
            TriggerEvent::BeginCombatYours
        }
        "Phase"
            if !matches!(p.get("ValidPlayer").map(|s| s.as_str()), Some("You"))
                && matches!(
                    p.get("ValidPlayer").map(|s| s.as_str()),
                    None | Some("Player") | Some("Opponent") | Some("Player.Opponent")
                ) =>
        {
            let step = match p.get("Phase")?.as_str() {
                "Upkeep" => Step::Upkeep,
                "Draw" => Step::Draw,
                "BeginCombat" => Step::BeginCombat,
                "End of Turn" => Step::End,
                "Main2" => Step::Main2,
                other => {
                    fail(format!("trigger phase {other}"));
                    return None;
                }
            };
            let who = match p.get("ValidPlayer").map(|s| s.as_str()) {
                Some("Opponent") | Some("Player.Opponent") => Some(Who::Opponents),
                _ => None,
            };
            TriggerEvent::StepOf { step, who }
        }
        "Phase"
            if p.get("ValidPlayer").map(|s| s.as_str()) == Some("You")
                && matches!(
                    p.get("Phase").map(|s| s.as_str()),
                    Some("Draw") | Some("Main2")
                ) =>
        {
            let step = if p.get("Phase").map(|s| s == "Draw").unwrap_or(false) {
                Step::Draw
            } else {
                Step::Main2
            };
            TriggerEvent::StepOf {
                step,
                who: Some(Who::You),
            }
        }
        "AttackersDeclared"
            if p.get("AttackingPlayer")
                .map(|s| s == "You")
                .unwrap_or(false)
                && !p.contains_key("ValidAttackers") =>
        {
            TriggerEvent::YouAttack
        }
        "AttackersDeclared" | "AttackersDeclaredOneTarget" if p.contains_key("ValidAttackers") => {
            let who = match p.get("AttackingPlayer").map(|s| s.as_str()) {
                Some("You") => Some(Who::You),
                Some("Opponent") | Some("Player.Opponent") => Some(Who::Opponents),
                None | Some("Player") => None,
                Some(o) => {
                    fail(format!("attacking player {o}"));
                    return None;
                }
            };
            if mode == "AttackersDeclaredOneTarget" {
                fail("trigger AttackersDeclaredOneTarget");
                return None;
            }
            TriggerEvent::AttackWith {
                filter: valid(p.get("ValidAttackers")?)?,
                who,
            }
        }
        "Attacks" if p.get("Alone").map(|s| s == "True").unwrap_or(false) => {
            TriggerEvent::AttacksAlone(valid(vc.unwrap_or("Creature"))?)
        }
        "Phase" if p.get("ValidPlayer").map(|s| s.as_str()) == Some("You") => {
            match p.get("Phase")?.as_str() {
                "Upkeep" => TriggerEvent::UpkeepYours,
                "End of Turn" => TriggerEvent::EndStepYours,
                other => {
                    fail(format!("trigger phase {other}"));
                    return None;
                }
            }
        }
        other => {
            fail(format!("trigger {other} {}", vc.unwrap_or("")));
            return None;
        }
    })
}

/// A static with an "as long as" restriction: the inner static, applied while it holds.
fn conditional_static(
    p: &BTreeMap<String, String>,
    face: &ForgeFace,
    fd: &mut FaceDef,
) -> Option<()> {
    let cond = condition(p, face)?.unwrap();
    let mut q = p.clone();
    for k in [
        "IsPresent",
        "PresentCompare",
        "PresentDefined",
        "PresentZone",
        "PresentPlayer",
        "CheckSVar",
        "SVarCompare",
        "Condition",
    ] {
        q.remove(k);
    }
    let mut tmp = fd.clone();
    tmp.statics.clear();
    let kw_before = tmp.keywords;
    static_line(&q, face, &mut tmp)?;
    if tmp.keywords != kw_before && tmp.cda_count.is_none() {
        // "As long as ..., this has flying": a conditional self keyword grant.
        let added = KeywordSet(tmp.keywords.0 & !kw_before.0);
        tmp.statics.push(StaticDef::Buff {
            scope: crate::behavior::BuffScope::SelfOnly,
            power: Amount::N(0),
            toughness: Amount::N(0),
            negate: (false, false),
            keywords: added,
        });
        tmp.keywords = kw_before;
    }
    if tmp.keywords != kw_before || tmp.statics.is_empty() || tmp.cda_count.is_some() {
        fail("conditional self keyword");
        return None;
    }
    // Each static the line produced applies while the condition holds.
    for inner in tmp.statics {
        fd.statics.push(StaticDef::Conditional {
            condition: cond.clone(),
            inner: Box::new(inner),
        });
    }
    Some(())
}

fn static_line(p: &BTreeMap<String, String>, face: &ForgeFace, fd: &mut FaceDef) -> Option<()> {
    // "As long as this has eight or more charge counters on it, it's a creature" (Station,
    // level up): Affected$ Card.<props> on itself is a condition on itself.
    if p.get("AffectedDefined")
        .map(|s| s == "Self")
        .unwrap_or(false)
        && !p.contains_key("IsPresent")
        && p.get("Affected")
            .map(|a| a.starts_with("Card.") && a.contains("counters_"))
            .unwrap_or(false)
    {
        let mut q = p.clone();
        let props = q.remove("Affected").unwrap();
        q.insert("IsPresent".into(), props);
        q.insert("PresentDefined".into(), "Self".into());
        return static_line(&q, face, fd);
    }
    if matches!(
        p.get("Mode").map(|s| s.as_str()),
        Some("Continuous" | "CantBlockBy" | "CantAttack" | "CantBlock" | "CantAttack,CantBlock")
    ) && (p.contains_key("IsPresent")
        || p.contains_key("CheckSVar")
        || p.contains_key("Condition"))
    {
        return conditional_static(p, face, fd);
    }
    match p.get("Mode")?.as_str() {
        "AlternativeCost" => {
            known_or_fail(
                p,
                &[
                    "Mode",
                    "ValidSA",
                    "ValidCard",
                    "ValidPlayer",
                    "Cost",
                    "EffectZone",
                    "IsPresent",
                    "PresentCompare",
                    "Condition",
                    "CheckSVar",
                    "SVarCompare",
                ],
            )?;
            let self_spell = p.get("ValidSA").map(|s| s == "Spell.Self").unwrap_or(false)
                || p.get("ValidCard")
                    .map(|s| s == "Card.Self")
                    .unwrap_or(false);
            if !self_spell {
                fail("AlternativeCost for other spells");
                return None;
            }
            let cs = p.get("Cost")?;
            // Mana part plus PayLife<N>, ExileFromHand<1/Valid>, Sac<1/Valid/desc>.
            let (mut life, mut exile, mut sac) = (0u32, None, None);
            let (mut sac_n, mut ret) = (0u32, None);
            let mut mana_parts = vec![];
            for t in cs.split_whitespace() {
                if let Some(x) = t.strip_prefix("PayLife<").and_then(|x| x.strip_suffix('>')) {
                    life = x.parse().ok()?;
                } else if let Some(x) = t
                    .strip_prefix("ExileFromHand<")
                    .and_then(|x| x.strip_suffix('>'))
                {
                    let mut it = x.split('/');
                    if it.next() != Some("1") {
                        fail("AlternativeCost with non-mana cost");
                        return None;
                    }
                    exile = Some(valid(
                        it.next()?
                            .trim_end_matches("+Other")
                            .replace(".Other", "")
                            .as_str(),
                    )?);
                } else if let Some(x) = t.strip_prefix("Sac<").and_then(|x| x.strip_suffix('>')) {
                    let mut it = x.split('/');
                    let Some(n) = it.next().and_then(|n| n.parse::<u32>().ok()) else {
                        fail("AlternativeCost with non-mana cost");
                        return None;
                    };
                    sac_n = n;
                    sac = Some(Selector {
                        controller: Some(Who::You),
                        ..valid(it.next()?)?
                    });
                } else if let Some(x) = t.strip_prefix("Return<").and_then(|x| x.strip_suffix('>'))
                {
                    let mut it = x.split('/');
                    let Some(n) = it.next().and_then(|n| n.parse::<u32>().ok()) else {
                        fail("AlternativeCost with non-mana cost");
                        return None;
                    };
                    ret = Some((
                        n,
                        Selector {
                            controller: Some(Who::You),
                            ..valid(it.next()?)?
                        },
                    ));
                } else if t.contains('<') {
                    fail("AlternativeCost with non-mana cost");
                    return None;
                } else {
                    mana_parts.push(t);
                }
            }
            let cost = if mana_parts.is_empty() {
                ManaCost::generic(0)
            } else {
                mana_cost(&mana_parts.join(" "))?
            };
            if exile.is_some() || sac.is_some() || ret.is_some() {
                set_static_note("the card exiled or permanent sacrificed for the alternative cost is chosen by a fixed rule (lowest mana value)");
            }
            let cond = condition(p, face)?;
            fd.alt_costs.push(AltCost {
                cost,
                condition: cond,
                spell: None,
                label: "alternative cost".into(),
                life,
                exile_from_hand: exile,
                sacrifice: sac,
                sacrifice_n: sac_n,
                return_to_hand: ret,
                times: 0,
                ..Default::default()
            });
        }
        "CantBlockBy" => {
            known_or_fail(p, &["Mode", "ValidAttacker", "ValidBlocker"])?;
            let attacker = valid(p.get("ValidAttacker")?)?;
            let blocker = match p.get("ValidBlocker") {
                Some(b) => Some(valid(b)?),
                None => None,
            };
            let plain_self = Selector {
                any_type: attacker.any_type.clone(),
                self_only: true,
                ..Default::default()
            };
            if blocker.is_none() && attacker == plain_self {
                fd.keywords.insert(Keyword::CantBeBlocked);
            } else {
                fd.statics
                    .push(StaticDef::CantBlockBy { attacker, blocker });
            }
        }
        m if m.split(',').all(|x| x == "CantAttack" || x == "CantBlock") => {
            known_or_fail(p, &["Mode", "ValidCard"])?;
            let scope = match p.get("ValidCard")?.as_str() {
                "Card.Self" | "Creature.Self" => crate::behavior::BuffScope::SelfOnly,
                "Creature.EnchantedBy" | "Card.EnchantedBy" | "Creature.EquippedBy" => {
                    crate::behavior::BuffScope::Attached
                }
                v => crate::behavior::BuffScope::Matching(valid(v)?),
            };
            if scope == crate::behavior::BuffScope::SelfOnly && !m.contains("CantAttack") {
                fd.keywords.insert(Keyword::CantBlock);
            } else {
                fd.statics.push(StaticDef::Restrict {
                    scope,
                    cant_attack: m.contains("CantAttack"),
                    cant_block: m.contains("CantBlock"),
                });
            }
        }
        "MustAttack"
            if p.get("ValidCreature")
                .map(|s| s == "Card.Self")
                .unwrap_or(false)
                && p.keys().all(|k| {
                    ["Mode", "ValidCreature", "Description", "Secondary"].contains(&k.as_str())
                }) =>
        {
            fd.must_attack = true;
        }
        "MustAttack" => {
            // "Enchanted creature attacks each combat if able", "creatures your opponents
            // control attack each combat if able".
            known_or_fail(p, &["Mode", "ValidCreature"])?;
            let scope = match p.get("ValidCreature").map(|s| s.as_str()) {
                Some("Creature.EnchantedBy")
                | Some("Card.EnchantedBy")
                | Some("Creature.EquippedBy") => crate::behavior::BuffScope::Attached,
                Some(v) if !v.contains("Remembered") && !v.contains("Self") => {
                    crate::behavior::BuffScope::Matching(valid(v)?)
                }
                _ => {
                    fail("static MustAttack");
                    return None;
                }
            };
            fd.statics.push(StaticDef::MustAttack(scope));
        }
        "CantAttackUnless"
            if p.get("ValidCard").map(|s| s == "Creature").unwrap_or(false)
                && p.get("Cost").and_then(|c| c.parse::<u32>().ok()).is_some() =>
        {
            known_or_fail(p, &["Mode", "ValidCard", "Target", "Cost"])?;
            let mut you = false;
            let mut planeswalkers = false;
            for t in p.get("Target")?.split(',') {
                match t {
                    "You" => you = true,
                    "Planeswalker.YouCtrl" => planeswalkers = true,
                    _ => {
                        fail("static CantAttackUnless");
                        return None;
                    }
                }
            }
            fd.statics.push(StaticDef::AttackTax {
                n: p.get("Cost")?.parse().ok()?,
                you,
                planeswalkers,
            });
        }
        "CantBeCast" => {
            known_or_fail(
                p,
                &[
                    "Mode",
                    "ValidCard",
                    "Caster",
                    "Condition",
                    "NumLimitEachTurn",
                ],
            )?;
            let (caster, not_own_turn) = match p.get("Caster").map(|s| s.as_str()) {
                Some("You") => (Who::You, false),
                Some("Opponent") | Some("Player.Opponent") => (Who::Opponents, false),
                None | Some("Player") => (Who::Any, false),
                Some("Player.!Active") => (Who::Any, true),
                Some("You.!Active") => (Who::You, true),
                Some(c) => {
                    fail(format!("static CantBeCast caster {c}"));
                    return None;
                }
            };
            let your_turn = match p.get("Condition").map(|s| s.as_str()) {
                None => false,
                Some("PlayerTurn") => true,
                Some(c) => {
                    fail(format!("static CantBeCast condition {c}"));
                    return None;
                }
            };
            let limit = match p.get("NumLimitEachTurn") {
                None => None,
                Some(n) => Some(n.parse().ok()?),
            };
            let filter = valid(p.get("ValidCard").map(|s| s.as_str()).unwrap_or("Card"))?;
            fd.statics.push(StaticDef::CantCast {
                filter,
                caster,
                your_turn,
                not_own_turn,
                limit,
            });
        }
        "Panharmonicon" => {
            known_or_fail(
                p,
                &[
                    "Mode",
                    "ValidMode",
                    "ValidCard",
                    "ValidCause",
                    "Destination",
                ],
            )?;
            if p.get("ValidMode").map(|s| s.as_str()) != Some("ChangesZone,ChangesZoneAll")
                || p.get("Destination").map(|s| s.as_str()) != Some("Battlefield")
            {
                fail("static Panharmonicon");
                return None;
            }
            fd.statics.push(StaticDef::ExtraTrigger {
                cause: valid(
                    p.get("ValidCause")
                        .map(|s| s.as_str())
                        .unwrap_or("Permanent"),
                )?,
                by: valid(p.get("ValidCard")?)?,
            });
        }
        "CastWithFlash" => {
            known_or_fail(
                p,
                &["Mode", "ValidCard", "ValidSA", "Caster", "AffectedZone"],
            )?;
            if p.get("Caster").map(|s| s != "You").unwrap_or(true)
                || p.get("ValidSA").map(|s| s != "Spell").unwrap_or(false)
            {
                fail("static CastWithFlash");
                return None;
            }
            fd.statics
                .push(StaticDef::FlashFor(valid(p.get("ValidCard")?)?));
        }
        "RaiseCost" => kw::raise_cost(p, face, fd)?,
        m if m != "Continuous" && m != "ReduceCost" => {
            fail(format!("static {m}"));
            return None;
        }
        "Continuous" if p.contains_key("AdjustLandPlays") => {
            known_or_fail(p, &["Mode", "Affected", "AdjustLandPlays"])?;
            let all = match p.get("Affected").map(|s| s.as_str()) {
                Some("You") => false,
                Some("Player") => true,
                _ => {
                    fail("param AdjustLandPlays");
                    return None;
                }
            };
            let Some(n) = p.get("AdjustLandPlays").and_then(|s| s.parse().ok()) else {
                fail("param AdjustLandPlays");
                return None;
            };
            fd.statics.push(StaticDef::ExtraLandPlays { n, all });
        }
        "Continuous"
            if p.get("SetMaxHandSize")
                .map(|s| s == "Unlimited")
                .unwrap_or(false)
                && p.get("Affected").map(|s| s == "You").unwrap_or(false) =>
        {
            known_or_fail(p, &["Mode", "Affected", "SetMaxHandSize"])?;
            fd.statics.push(StaticDef::NoMaxHandSize);
        }
        "Continuous"
            if p.get("AffectedZone")
                .map(|z| z == "Battlefield")
                .unwrap_or(false) =>
        {
            // "AffectedZone$ Battlefield" is the default: drop it and translate normally.
            let mut q = p.clone();
            q.remove("AffectedZone");
            return static_line(&q, face, fd);
        }
        "Continuous" if p.contains_key("AffectedZone") => {
            // Play permissions from other zones; "may look at the top card" is information only.
            known_or_fail(
                p,
                &["Mode", "Affected", "AffectedZone", "MayPlay", "MayLookAt"],
            )?;
            let zone = match p.get("AffectedZone")?.as_str() {
                "Graveyard" => "graveyard",
                "Library" => "library_top",
                z => {
                    fail(format!("play from zone {z}"));
                    return None;
                }
            };
            if p.contains_key("MayLookAt") && !p.contains_key("MayPlay") {
                return Some(());
            }
            if !p.get("MayPlay").map(|s| s == "True").unwrap_or(false) {
                fail("AffectedZone without MayPlay");
                return None;
            }
            let aff = p.get("Affected")?;
            let base = aff
                .replace("+TopLibrary", "")
                .replace(".TopLibrary", ".")
                .replace(".+", ".")
                .replace("YouOwn", "YouCtrl");
            let base = base.trim_end_matches('.').to_string();
            if zone == "library_top" && !aff.contains("TopLibrary") {
                fail("play from library (not top)");
                return None;
            }
            let sel = valid(&base)?;
            let lands_only =
                sel.any_type == vec![CardType::Land] || sel.all_types == vec![CardType::Land];
            let any_type = sel.any_type.is_empty() && sel.all_types.is_empty();
            fd.statics.push(StaticDef::MayPlayFrom {
                zone: zone.to_string(),
                lands: lands_only || any_type,
                spells: if lands_only || zone == "graveyard" {
                    if zone == "graveyard" && !lands_only {
                        fail("cast spells from graveyard");
                        return None;
                    }
                    None
                } else {
                    Some(Selector {
                        controller: None,
                        ..sel
                    })
                },
            });
        }
        "Continuous"
            if (p.contains_key("RemoveAllAbilities")
                || p.contains_key("RemoveCardTypes")
                || p.contains_key("RemoveCreatureTypes")
                || p.contains_key("RemoveLandTypes")
                || p.contains_key("SetPower")
                || p.contains_key("SetToughness"))
                && matches!(
                    p.get("AffectedDefined").map(|s| s.as_str()),
                    Some("Enchanted") | Some("Equipped") | Some("Self")
                ) =>
        {
            // "Enchanted creature is a 3/3 green Elk creature and loses all other abilities."
            known_or_fail(
                p,
                &[
                    "Mode",
                    "Affected",
                    "AffectedDefined",
                    "AddType",
                    "RemoveCardTypes",
                    "RemoveCreatureTypes",
                    "RemoveLandTypes",
                    "RemoveAllAbilities",
                    "SetPower",
                    "SetToughness",
                    "SetColor",
                    "AddKeyword",
                    "AddAbility",
                    "RemoveSubTypes",
                    "RemoveArtifactTypes",
                    "RemoveEnchantmentTypes",
                ],
            )?;
            let scope = if p
                .get("AffectedDefined")
                .map(|s| s == "Self")
                .unwrap_or(false)
            {
                crate::behavior::BuffScope::SelfOnly
            } else {
                crate::behavior::BuffScope::Attached
            };
            let (mut types, mut subtypes) = (vec![], vec![]);
            if let Some(at) = p.get("AddType") {
                for t in at.split(" & ") {
                    let t = t.trim();
                    match ctype(t) {
                        Some(Some(ct)) => types.push(ct),
                        _ if is_subtype(t) => subtypes.push(t.to_string()),
                        _ => {
                            fail(format!("AddType {t}"));
                            return None;
                        }
                    }
                }
            }
            let num = |k: &str| -> Option<Option<i32>> {
                match p.get(k) {
                    None => Some(None),
                    Some(v) => match v.parse::<i32>() {
                        Ok(n) => Some(Some(n)),
                        Err(_) => {
                            fail(format!("becomes {k} {v}"));
                            None
                        }
                    },
                }
            };
            let (power, toughness) = (num("SetPower")?, num("SetToughness")?);
            let colors = match p.get("SetColor").map(|s| s.as_str()) {
                None => None,
                Some("Colorless") => Some(mtg_cards::Colors::NONE),
                Some(c) => {
                    let mut letters = vec![];
                    for w in c.split([',', ' ']).filter(|w| !w.is_empty() && *w != "&") {
                        letters.push(match w {
                            "White" => "W",
                            "Blue" => "U",
                            "Black" => "B",
                            "Red" => "R",
                            "Green" => "G",
                            _ => {
                                fail(format!("becomes color {w}"));
                                return None;
                            }
                        });
                    }
                    Some(mtg_cards::Colors::from_letters(&letters))
                }
            };
            let mut keywords = KeywordSet::default();
            if let Some(k) = p.get("AddKeyword") {
                for w in k.split(" & ") {
                    match Keyword::parse(w.trim()) {
                        Some(x) => keywords.insert(x),
                        None => {
                            fail(format!(
                                "static keyword {}",
                                w.split(':').next().unwrap_or(w)
                            ));
                            return None;
                        }
                    }
                }
            }
            if p.contains_key("RemoveSubTypes")
                || p.contains_key("RemoveArtifactTypes")
                || p.contains_key("RemoveEnchantmentTypes")
            {
                fail("becomes: removing other subtypes");
                return None;
            }
            // Granted abilities ("... with '{T}: Add {C}'").
            if let Some(names) = p.get("AddAbility") {
                for name in names.split(" & ").flat_map(|x| x.split(',')) {
                    let body = face.svars.get(name.trim())?;
                    let ap = params(body);
                    if ap.get("AB").map(|s| s.as_str()) == Some("Mana") {
                        let (m, _) = mana_ability(&ap, face)?;
                        let filter = match scope {
                            crate::behavior::BuffScope::SelfOnly => Selector {
                                self_only: true,
                                ..Default::default()
                            },
                            _ => Selector {
                                attached_by_source: true,
                                ..Default::default()
                            },
                        };
                        fd.statics.push(StaticDef::GrantMana { filter, ability: m });
                    } else {
                        let ab = translate_ability_svar(face, name.trim())?;
                        fd.statics.push(StaticDef::GrantAbility {
                            scope: scope.clone(),
                            ability: Box::new(ab),
                        });
                    }
                }
            }
            fd.statics.push(StaticDef::Becomes {
                scope,
                types,
                subtypes,
                remove_card_types: p.contains_key("RemoveCardTypes"),
                remove_creature_types: p.contains_key("RemoveCreatureTypes"),
                remove_land_types: p.contains_key("RemoveLandTypes"),
                power,
                toughness,
                colors,
                remove_abilities: p.contains_key("RemoveAllAbilities"),
                keywords,
            });
        }
        "Continuous"
            if p.contains_key("AddType")
                && !p.contains_key("RemoveCardTypes")
                && !p.contains_key("RemoveCreatureTypes")
                && !p.contains_key("RemoveAllAbilities")
                && !p.contains_key("AffectedZone")
                && !p.contains_key("SetPower") =>
        {
            let mut types = vec![];
            let mut subtypes = vec![];
            let mut all_basic = false;
            for t in p.get("AddType")?.split(" & ") {
                let t = t.trim();
                match ctype(t) {
                    Some(Some(ct)) => types.push(ct),
                    _ if t == "AllBasicLandType" => all_basic = true,
                    _ if is_subtype(t) => subtypes.push(t.to_string()),
                    _ => {
                        fail(format!("AddType {t}"));
                        return None;
                    }
                }
            }
            let scope = match (
                p.get("AffectedDefined").map(|s| s.as_str()),
                p.get("Affected").map(|s| s.as_str()),
            ) {
                (Some("Self"), _) | (None, Some("Card.Self")) => {
                    crate::behavior::BuffScope::SelfOnly
                }
                (Some("Enchanted") | Some("Equipped"), _) => crate::behavior::BuffScope::Attached,
                (None, Some(a)) => crate::behavior::BuffScope::Matching(valid(a)?),
                _ => {
                    fail("AddType scope");
                    return None;
                }
            };
            let rest = p.keys().any(|k| {
                ![
                    "Mode",
                    "Affected",
                    "AffectedDefined",
                    "AddType",
                    "Description",
                ]
                .contains(&k.as_str())
            });
            fd.statics.push(StaticDef::AddTypes {
                scope,
                types,
                subtypes,
                all_basic_land_types: all_basic,
            });
            if rest {
                // "Enchanted creature gets +4/+4, has flying, and is an Angel": the rest as usual.
                let mut q = p.clone();
                q.remove("AddType");
                static_line(&q, face, fd)?;
            }
        }
        "Continuous" if p.contains_key("AddTrigger") => {
            let mut q = p.clone();
            q.remove("AddTrigger");
            q.remove("AddSVar");
            let scope = match (
                q.get("AffectedDefined").map(|s| s.as_str()),
                q.get("Affected").map(|s| s.as_str()),
            ) {
                (Some("Self"), _) | (None, Some("Card.Self")) => {
                    crate::behavior::BuffScope::SelfOnly
                }
                (Some("Enchanted") | Some("Equipped"), _) => crate::behavior::BuffScope::Attached,
                (None, Some(a))
                    if matches!(
                        a,
                        "Creature.EquippedBy"
                            | "Creature.EnchantedBy"
                            | "Card.EquippedBy"
                            | "Card.EnchantedBy"
                    ) =>
                {
                    crate::behavior::BuffScope::Attached
                }
                (None, Some(a)) => crate::behavior::BuffScope::Matching(valid(a)?),
                _ => {
                    fail("AddTrigger scope");
                    return None;
                }
            };
            for name in p.get("AddTrigger")?.split(" & ").flat_map(|x| x.split(',')) {
                let t = translate_trigger_svar(face, name.trim())?;
                fd.statics.push(StaticDef::GrantTrigger {
                    scope: scope.clone(),
                    trigger: Box::new(t),
                });
            }
            // Anything else on the line (P/T, keywords) is translated as usual.
            let rest: Vec<&String> = q
                .keys()
                .filter(|k| {
                    !["Mode", "Affected", "AffectedDefined", "Description"].contains(&k.as_str())
                })
                .collect();
            if !rest.is_empty() {
                static_line(&q, face, fd)?;
            }
        }
        "Continuous"
            if p.contains_key("AddAbility")
                && !p.contains_key("IsPresent")
                && !p.contains_key("Condition")
                && !p.contains_key("CheckSVar")
                && p.get("AddAbility")
                    .and_then(|n| face.svars.get(n))
                    .map(|b| params(b).get("AB").map(|s| s != "Mana").unwrap_or(true))
                    .unwrap_or(false) =>
        {
            // "Equipped creature has '{T}: This creature deals 1 damage to any target.'"
            let scope = match (
                p.get("AffectedDefined").map(|s| s.as_str()),
                p.get("Affected").map(|s| s.as_str()),
            ) {
                (Some("Self"), _) | (None, Some("Card.Self")) => {
                    crate::behavior::BuffScope::SelfOnly
                }
                (Some("Enchanted") | Some("Equipped"), _) => crate::behavior::BuffScope::Attached,
                (None, Some(a)) => crate::behavior::BuffScope::Matching(valid(a)?),
                _ => {
                    fail("AddAbility scope");
                    return None;
                }
            };
            for name in p.get("AddAbility")?.split(" & ").flat_map(|x| x.split(',')) {
                let ab = translate_ability_svar(face, name.trim())?;
                fd.statics.push(StaticDef::GrantAbility {
                    scope: scope.clone(),
                    ability: Box::new(ab),
                });
            }
            let mut q = p.clone();
            q.remove("AddAbility");
            q.remove("AddSVar");
            let rest = q.keys().any(|k| {
                !["Mode", "Affected", "AffectedDefined", "Description"].contains(&k.as_str())
            });
            if rest {
                static_line(&q, face, fd)?;
            }
        }
        "Continuous" if p.contains_key("AddAbility") => {
            known_or_fail(p, &["Mode", "Affected", "AffectedDefined", "AddAbility"])?;
            let ab = face.svars.get(p.get("AddAbility")?)?;
            let ap = params(ab);
            if ap.get("AB").map(|s| s.as_str()) != Some("Mana") {
                fail("static AddAbility (non-mana)");
                return None;
            }
            let (m, _) = mana_ability(&ap, face)?;
            let filter = match p.get("AffectedDefined").map(|s| s.as_str()) {
                None => valid(p.get("Affected")?)?,
                Some("Enchanted") | Some("Equipped") => Selector {
                    attached_by_source: true,
                    ..Default::default()
                },
                Some(d) => {
                    fail(format!("AddAbility for {d}"));
                    return None;
                }
            };
            fd.statics.push(StaticDef::GrantMana { filter, ability: m });
        }
        "Continuous" => {
            known_or_fail(
                p,
                &[
                    "Mode",
                    "Affected",
                    "AffectedDefined",
                    "AddPower",
                    "AddToughness",
                    "AddKeyword",
                    "CharacteristicDefining",
                    "SetPower",
                    "SetToughness",
                    "AddSVar",
                ],
            )?;
            if p.get("CharacteristicDefining")
                .map(|s| s == "True")
                .unwrap_or(false)
            {
                let sp = p.get("SetPower")?;
                let power_only = !p.contains_key("SetToughness");
                if !power_only && p.get("SetToughness") != Some(sp) {
                    fail("CDA with different power and toughness");
                    return None;
                }
                let sv = face.svars.get(sp)?;
                let Some(v) = sv.strip_prefix("Count$Valid ") else {
                    fail(format!(
                        "CDA amount {}",
                        sv.split([' ', '/']).next().unwrap_or("")
                    ));
                    return None;
                };
                fd.cda_count = Some(valid(v)?);
                fd.cda_power_only = power_only;
                return Some(());
            }
            let mut kw = KeywordSet::default();
            if let Some(k) = p.get("AddKeyword") {
                for w in k.split(" & ") {
                    match Keyword::parse(w) {
                        Some(x) => kw.insert(x),
                        None => {
                            fail(format!(
                                "static keyword {}",
                                w.split(':').next().unwrap_or(w)
                            ));
                            return None;
                        }
                    }
                }
            }
            if p.contains_key("SetPower") || p.contains_key("SetToughness") {
                fail("static SetPower");
                return None;
            }
            // Amounts: fixed numbers, or SVars counting permanents / counters on the source.
            let amt = |k: &str| -> Option<(crate::script::Amount, bool)> {
                use crate::script::Amount;
                let Some(v) = p.get(k) else {
                    return Some((Amount::N(0), false));
                };
                if let Ok(n) = v.trim_start_matches('+').parse::<i32>() {
                    return Some((Amount::N(n), false));
                }
                let neg = v.starts_with('-');
                let name = v.trim_start_matches(['+', '-']);
                let sv = face.svars.get(name)?;
                match svar_amount(sv)? {
                    Amount::X | Amount::SourcePower => {
                        fail("static amount X/own power");
                        None
                    }
                    a => Some((a, neg)),
                }
            };
            let (pa, pn) = amt("AddPower")?;
            let (ta, tn) = amt("AddToughness")?;
            let fixed = |a: &crate::script::Amount, neg: bool| match a {
                crate::script::Amount::N(n) => Some(if neg { -n } else { *n }),
                _ => None,
            };
            let fixed_pt = match (fixed(&pa, pn), fixed(&ta, tn)) {
                (Some(a), Some(b)) => Some((a, b)),
                _ => None,
            };
            let buff = |scope: crate::behavior::BuffScope| StaticDef::Buff {
                scope,
                power: pa.clone(),
                toughness: ta.clone(),
                negate: (pn, tn),
                keywords: kw,
            };
            let attached_like = |a: &str| {
                matches!(
                    a,
                    "Creature.EquippedBy"
                        | "Creature.EnchantedBy"
                        | "Card.EquippedBy"
                        | "Card.EnchantedBy"
                        | "Permanent.EnchantedBy"
                        | "Land.EnchantedBy"
                )
            };
            match (
                p.get("AffectedDefined").map(|s| s.as_str()),
                p.get("Affected").map(|s| s.as_str()),
            ) {
                (Some("Equipped") | Some("Enchanted"), _) | (None, Some(_))
                    if p.get("AffectedDefined").is_some()
                        || attached_like(p.get("Affected").unwrap()) =>
                {
                    match fixed_pt {
                        Some((pw, tg)) => fd.statics.push(StaticDef::Attached {
                            power: pw,
                            toughness: tg,
                            keywords: kw,
                        }),
                        None => fd.statics.push(buff(crate::behavior::BuffScope::Attached)),
                    }
                }
                (Some("Self"), _) | (None, Some("Card.Self")) => match fixed_pt {
                    Some((0, 0)) => fd.keywords = fd.keywords.union(kw),
                    _ => fd.statics.push(buff(crate::behavior::BuffScope::SelfOnly)),
                },
                (Some(x), _) => {
                    fail(format!("static AffectedDefined {x}"));
                    return None;
                }
                (None, None) => {
                    fail("static without Affected");
                    return None;
                }
                (None, Some(a)) => {
                    let sel = valid(a)?;
                    let simple = sel.controller == Some(Who::You)
                        && sel.not_types.is_empty()
                        && sel.token.is_none()
                        && sel.tapped.is_none()
                        && sel.any_type.len() <= 1
                        && !sel.needs_chars()
                        && sel.attacking.is_none()
                        && sel.legendary.is_none()
                        && !sel.chosen_type
                        && !sel.chosen_color
                        && !sel.remembered
                        && !sel.self_only
                        && sel.counters.is_empty()
                        && sel.basic == false
                        && sel.commander.is_none()
                        && sel.max_mv.is_none()
                        && sel.not_subtypes.is_empty()
                        && !sel.uses_state();
                    match fixed_pt {
                        Some((pw, tg)) if simple => {
                            let mut f = Filter {
                                you_control: true,
                                other: sel.other,
                                types: sel
                                    .any_type
                                    .iter()
                                    .chain(sel.all_types.iter())
                                    .copied()
                                    .collect(),
                                subtypes: sel.subtypes.clone(),
                                sel: None,
                            };
                            f.types.dedup();
                            fd.statics.push(StaticDef::Anthem {
                                filter: f,
                                power: pw,
                                toughness: tg,
                                keywords: kw,
                            });
                        }
                        _ => fd
                            .statics
                            .push(buff(crate::behavior::BuffScope::Matching(sel))),
                    }
                }
            }
        }
        "ReduceCost"
            if p.get("ValidCard")
                .map(|s| s == "Card.Self")
                .unwrap_or(false)
                && p.get("EffectZone").map(|s| s == "All").unwrap_or(false) =>
        {
            // "This spell costs {N} less to cast [for each ...] [if ...]".
            known_or_fail(
                p,
                &[
                    "Mode",
                    "ValidCard",
                    "Type",
                    "Amount",
                    "EffectZone",
                    "IsPresent",
                    "PresentCompare",
                    "CheckSVar",
                    "SVarCompare",
                ],
            )?;
            if p.get("Type").map(|s| s != "Spell").unwrap_or(false) {
                fail("self ReduceCost not for spells");
                return None;
            }
            let a = p.get("Amount")?;
            let amount = match a.parse::<i32>() {
                Ok(n) => Amount::N(n),
                Err(_) => {
                    let am = svar_amount(face.svars.get(a)?)?;
                    if matches!(
                        am,
                        Amount::X | Amount::SourcePower | Amount::CountersOnSelf(_)
                    ) {
                        fail("self ReduceCost amount");
                        return None;
                    }
                    am
                }
            };
            fd.cost_reductions.push(CostReduction {
                filter: Selector::default(),
                generic: 0,
                per: None,
                self_only: true,
                amount: Some(amount),
                condition: condition(p, face)?,
            });
        }
        "ReduceCost" => {
            known_or_fail(p, &["Mode", "ValidCard", "Type", "Activator", "Amount"])?;
            if p.get("Type").map(|s| s.as_str()) != Some("Spell")
                || p.get("Activator").map(|s| s.as_str()) != Some("You")
            {
                return None;
            }
            fd.cost_reductions.push(CostReduction {
                filter: valid(p.get("ValidCard").map(|s| s.as_str()).unwrap_or("Card"))?,
                generic: p.get("Amount")?.parse().ok()?,
                per: None,
                self_only: false,
                amount: None,
                condition: None,
            });
        }
        _ => return None,
    }
    Some(())
}

/// "Prevent all combat damage", "deals double that damage", "that much damage plus 2".
fn damage_replacement(
    p: &BTreeMap<String, String>,
    face: &ForgeFace,
    fd: &mut FaceDef,
) -> Option<LineStatus> {
    known_or_fail(
        p,
        &[
            "Event",
            "ActiveZones",
            "ValidSource",
            "ValidTarget",
            "Prevent",
            "ReplaceWith",
            "IsCombat",
            "Description",
            "PreventionEffect",
            "ExecuteMode",
            "Layer",
            "AlwaysReplace",
        ],
    )?;
    if p.get("ActiveZones")
        .map(|z| z != "Battlefield")
        .unwrap_or(false)
    {
        fail("damage replacement outside the battlefield");
        return None;
    }
    let kind = if p.get("Prevent").map(|s| s == "True").unwrap_or(false) {
        "prevent".to_string()
    } else {
        let rw = face.svars.get(p.get("ReplaceWith")?)?;
        let rp = params(rw);
        if let Some(n) = kw::prevent_some(&rp) {
            n
        } else if rp.get("DB").map(|s| s != "ReplaceEffect").unwrap_or(true)
            || rp
                .get("VarName")
                .map(|s| s != "DamageAmount")
                .unwrap_or(true)
            || rp.contains_key("SubAbility")
        {
            fail("damage replacement effect");
            return None;
        } else {
            let x = face.svars.get(rp.get("VarValue")?)?;
            match x.strip_prefix("ReplaceCount$DamageAmount/") {
                Some("Twice") => "double".to_string(),
                Some(r) if r.starts_with("Plus.") => format!(
                    "plus:{}",
                    r.trim_start_matches("Plus.").parse::<i32>().ok()?
                ),
                _ => {
                    fail(format!("damage replacement amount {x}"));
                    return None;
                }
            }
        }
    };
    // Source: drop emblem alternatives (emblems are not objects here).
    let source = match p.get("ValidSource") {
        None => None,
        Some(v) => {
            let parts: Vec<&str> = v.split(',').filter(|x| !x.starts_with("Emblem")).collect();
            match parts.as_slice() {
                ["Card"] | [] => None,
                _ => Some(valid(&parts.join(","))?),
            }
        }
    };
    let (mut to_players, mut objs): (Option<Option<Who>>, Vec<&str>) = (None, vec![]);
    for part in p
        .get("ValidTarget")
        .map(|s| s.as_str())
        .unwrap_or("Permanent,Player")
        .split(',')
    {
        match part {
            "You" => to_players = Some(Some(Who::You)),
            "Player" => to_players = Some(None),
            "Player.Opponent" | "Opponent" => to_players = Some(Some(Who::Opponents)),
            o => objs.push(o),
        }
    }
    let to_objects = if objs.is_empty() {
        None
    } else {
        Some(valid(&objs.join(","))?)
    };
    fd.statics.push(StaticDef::DamageMod {
        source,
        to_players,
        to_objects,
        combat: p.get("IsCombat").map(|s| s == "True"),
        kind,
    });
    Some(LineStatus::Implemented)
}

/// "Twice that many tokens", "that many plus one +1/+1 counters".
fn quantity_replacement(
    p: &BTreeMap<String, String>,
    face: &ForgeFace,
    fd: &mut FaceDef,
) -> Option<LineStatus> {
    let tokens = p.get("Event").map(|s| s == "CreateToken").unwrap_or(false);
    let ev = if tokens { "CreateToken" } else { "AddCounter" };
    known_or_fail(
        p,
        &[
            "Event",
            "ActiveZones",
            "ValidToken",
            "ValidCard",
            "ValidObject",
            "ValidCounterType",
            "ValidSource",
            "ValidPlayer",
            "ReplaceWith",
            "EffectOnly",
        ],
    )?;
    if p.get("ActiveZones")
        .map(|s| s != "Battlefield")
        .unwrap_or(false)
    {
        fail(format!("replacement {ev} outside the battlefield"));
        return None;
    }
    let mut approx = false;
    match p.get("ValidSource").map(|s| s.as_str()) {
        None => {}
        Some("You") => approx = true,
        Some(_) => {
            fail(format!("replacement {ev} source"));
            return None;
        }
    }
    if p.get("ValidPlayer").map(|s| s != "You").unwrap_or(false) {
        fail(format!("replacement {ev} player"));
        return None;
    }
    let raw = p
        .get(if tokens { "ValidToken" } else { "ValidCard" })
        .or_else(|| p.get("ValidObject"))
        .map(|s| s.as_str())
        .unwrap_or("Card.YouCtrl");
    // Players can get counters too (poison, energy); only permanents are modeled here.
    let parts: Vec<String> = raw
        .split(',')
        .filter(|x| {
            let pl = matches!(*x, "Player" | "You" | "Opponent");
            approx |= pl;
            !pl
        })
        .map(|x| {
            x.replace("+inZoneBattlefield", "")
                .replace(".inZoneBattlefield", "")
        })
        .collect();
    if parts.is_empty() {
        fail(format!("replacement {ev} on players"));
        return None;
    }
    let filter = valid(&parts.join(","))?;
    let sv = params(face.svars.get(p.get("ReplaceWith")?)?);
    if sv.contains_key("SubAbility") {
        fail(format!("replacement {ev} effect"));
        return None;
    }
    let kind = if tokens {
        if sv.get("DB").map(|s| s.as_str()) != Some("ReplaceToken")
            || sv.get("Type").map(|s| s.as_str()) != Some("Amount")
        {
            fail("replacement CreateToken effect");
            return None;
        }
        match sv.get("Amount").map(|s| s.as_str()) {
            None | Some("Twice") => "double".to_string(),
            Some("Thrice") => "triple".to_string(),
            Some(a) => {
                fail(format!("replacement CreateToken amount {a}"));
                return None;
            }
        }
    } else {
        if sv.get("DB").map(|s| s.as_str()) != Some("ReplaceCounter")
            || sv.contains_key("ValidSource")
        {
            fail("replacement AddCounter effect");
            return None;
        }
        let a = sv.get("Amount")?;
        let x = face.svars.get(a).map(|s| s.as_str()).unwrap_or(a.as_str());
        match x.strip_prefix("ReplaceCount$CounterNum/") {
            Some("Twice") => "double".to_string(),
            Some(r) if r.starts_with("Plus.") => {
                format!(
                    "plus:{}",
                    r.trim_start_matches("Plus.").parse::<i32>().ok()?
                )
            }
            _ => {
                fail(format!("replacement AddCounter amount {x}"));
                return None;
            }
        }
    };
    let counter = if tokens {
        None
    } else {
        p.get("ValidCounterType")
            .or_else(|| sv.get("ValidCounterType"))
            .cloned()
    };
    fd.statics.push(StaticDef::QuantityMod {
        tokens,
        filter,
        counter,
        kind,
    });
    Some(if approx {
        LineStatus::Approximated(format!(
            "{ev} replacement: applies to every source, permanents only"
        ))
    } else {
        LineStatus::Implemented
    })
}

fn replacement_line(
    p: &BTreeMap<String, String>,
    face: &ForgeFace,
    fd: &mut FaceDef,
) -> Option<LineStatus> {
    if p.get("Event").map(|s| s.as_str()) == Some("DamageDone") {
        return damage_replacement(p, face, fd);
    }
    if p.get("Event").map(|s| s.as_str()) == Some("Moved")
        && p.get("Destination").map(|s| s.as_str()) == Some("Graveyard")
    {
        return kw::grave_replacement(p, face, fd);
    }
    if p.get("Event").map(|s| s.as_str()) == Some("Untap")
        && p.get("ValidStepTurnToController").map(|s| s.as_str()) == Some("You")
        && p.get("Layer").map(|s| s.as_str()) == Some("CantHappen")
        && p.get("ValidCard")
            .map(|s| s != "Card.Self")
            .unwrap_or(false)
    {
        // "Enchanted creature doesn't untap during its controller's untap step."
        known_or_fail(
            p,
            &[
                "Event",
                "ActiveZones",
                "ValidCard",
                "ValidStepTurnToController",
                "Layer",
            ],
        )?;
        let vc = p.get("ValidCard")?;
        let scope = match vc.as_str() {
            "Creature.EnchantedBy"
            | "Card.EnchantedBy"
            | "Permanent.EnchantedBy"
            | "Card.AttachedBy"
            | "Creature.AttachedBy"
            | "Artifact.EnchantedBy"
            | "Land.EnchantedBy"
            | "Creature.EquippedBy" => crate::behavior::BuffScope::Attached,
            v => crate::behavior::BuffScope::Matching(valid(v)?),
        };
        fd.statics.push(StaticDef::NoUntap(scope));
        return Some(LineStatus::Implemented);
    }
    if p.get("Event").map(|s| s.as_str()) == Some("Untap")
        && p.get("ValidCard").map(|s| s.as_str()) == Some("Card.Self")
        && p.get("ValidStepTurnToController").map(|s| s.as_str()) == Some("You")
        && p.get("Layer").map(|s| s.as_str()) == Some("CantHappen")
        && p.len() == 5
    {
        // "This doesn't untap during your untap step."
        fd.keywords.insert(Keyword::DoesntUntap);
        return Some(LineStatus::Implemented);
    }
    if p.get("Event").map(|s| s.as_str()) == Some("Moved")
        && p.get("Destination").map(|s| s.as_str()) == Some("Battlefield")
        && p.get("ActiveZones").map(|s| s.as_str()) == Some("Battlefield")
        && p.get("ValidCard")
            .map(|s| s != "Card.Self")
            .unwrap_or(false)
    {
        // "Creatures your opponents control enter tapped."
        known_or_fail(
            p,
            &[
                "Event",
                "Destination",
                "ActiveZones",
                "ValidCard",
                "ReplaceWith",
            ],
        )?;
        let sv = params(face.svars.get(p.get("ReplaceWith")?)?);
        if sv.get("DB").map(|s| s.as_str()) != Some("Tap")
            || sv.get("ETB").map(|s| s.as_str()) != Some("True")
            || sv.len() != 3
        {
            fail("replacement Moved");
            return None;
        }
        fd.statics
            .push(StaticDef::EntersTapped(valid(p.get("ValidCard")?)?));
        return Some(LineStatus::Implemented);
    }
    if matches!(
        p.get("Event").map(|s| s.as_str()),
        Some("CreateToken") | Some("AddCounter")
    ) {
        return quantity_replacement(p, face, fd);
    }
    if p.get("Event").map(|s| s.as_str()) == Some("Counter")
        && p.get("ValidCard").map(|s| s.as_str()) == Some("Card.Self")
        && p.get("Layer").map(|s| s.as_str()) == Some("CantHappen")
        && !p.contains_key("ActiveZones")
    {
        fd.cant_be_countered = true;
        return Some(LineStatus::Implemented);
    }
    if p.get("Event")? != "Moved"
        || p.get("ValidCard")? != "Card.Self"
        || p.get("Destination")? != "Battlefield"
    {
        fail(format!(
            "replacement {}",
            p.get("Event").cloned().unwrap_or_default()
        ));
        return None;
    }
    let sv = params(face.svars.get(p.get("ReplaceWith")?)?);
    if sv.get("DB")? != "Tap" || sv.get("ETB")? != "True" || sv.get("Defined")? != "Self" {
        fail(format!(
            "replacement ETB {}",
            sv.get("DB").cloned().unwrap_or_default()
        ));
        return None;
    }
    fd.enters_tapped = true;
    let conditional = sv
        .keys()
        .any(|k| k.starts_with("Condition") || k == "UnlessCost")
        || p.keys()
            .any(|k| k.starts_with("Condition") || k == "UnlessCost" || k == "CheckSVar");
    Some(if conditional {
        LineStatus::Approximated("conditional 'enters tapped': always enters tapped".into())
    } else {
        LineStatus::Implemented
    })
}

fn desc(p: &BTreeMap<String, String>, raw: &str) -> String {
    p.get("SpellDescription")
        .or(p.get("TriggerDescription"))
        .or(p.get("Description"))
        .cloned()
        .unwrap_or_else(|| raw.chars().take(100).collect())
}

thread_local! {
    static FACE_INDEX: std::cell::RefCell<usize> = const { std::cell::RefCell::new(0) };
}

/// Translate one face. `base` comes from the Scryfall card (names, costs, types, P/T).
/// Translate a granted trigger (an SVar holding a "Mode$ ..." trigger line) with the normal
/// trigger translation. Diagnostics of the card being translated are left untouched.
/// An activated ability written in an SVar ("AB$ ..."), for granting to other permanents.
fn translate_ability_svar(ff: &ForgeFace, name: &str) -> Option<AbilityDef> {
    let line = ff.svars.get(name)?.clone();
    let mini = ForgeFace {
        name: ff.name.clone(),
        lines: vec![("A".to_string(), line)],
        svars: ff.svars.clone(),
    };
    let saved = LINE_REASONS.with(|r| std::mem::take(&mut *r.borrow_mut()));
    let mut notes = vec![];
    let fd = translate_face(&mini, FaceDef::default(), &mut notes);
    let reasons = LINE_REASONS.with(|r| std::mem::replace(&mut *r.borrow_mut(), saved));
    SVAR_CTX.with(|c| *c.borrow_mut() = ff.svars.clone());
    if let Some(r) = reasons.first() {
        fail(format!("granted ability: {}", r.2));
        return None;
    }
    match (fd.activated.as_slice(), fd.lines.first().map(|l| &l.status)) {
        ([ActivatedDef::Ability(a)], Some(LineStatus::Implemented)) => Some(a.clone()),
        _ => {
            fail("granted ability (approximated or several)");
            None
        }
    }
}

/// A temporary effect's trigger: a triggered ability, or a mana boost for "whenever a land is
/// tapped for mana" (High Tide).
fn translate_effect_trigger(ff: &ForgeFace, name: &str) -> Option<StaticDef> {
    let line = ff.svars.get(name)?.clone();
    if params(&line)
        .get("Mode")
        .map(|m| m == "TapsForMana")
        .unwrap_or(false)
    {
        let mini = ForgeFace {
            name: ff.name.clone(),
            lines: vec![("T".to_string(), line)],
            svars: ff.svars.clone(),
        };
        let saved = LINE_REASONS.with(|r| std::mem::take(&mut *r.borrow_mut()));
        let mut notes = vec![];
        let fd = translate_face(&mini, FaceDef::default(), &mut notes);
        let reasons = LINE_REASONS.with(|r| std::mem::replace(&mut *r.borrow_mut(), saved));
        SVAR_CTX.with(|c| *c.borrow_mut() = ff.svars.clone());
        if let Some(r) = reasons.first() {
            fail(format!("effect trigger: {}", r.2));
            return None;
        }
        return match fd.statics.as_slice() {
            [st @ StaticDef::ManaBoost { .. }] => Some(st.clone()),
            _ => {
                fail("effect trigger TapsForMana");
                None
            }
        };
    }
    Some(StaticDef::EffectTrigger(Box::new(translate_trigger_svar(
        ff, name,
    )?)))
}

fn translate_trigger_svar(ff: &ForgeFace, name: &str) -> Option<TriggerDef> {
    let line = ff.svars.get(name)?.clone();
    let mini = ForgeFace {
        name: ff.name.clone(),
        lines: vec![("T".to_string(), line)],
        svars: ff.svars.clone(),
    };
    let saved = LINE_REASONS.with(|r| std::mem::take(&mut *r.borrow_mut()));
    let mut notes = vec![];
    let fd = translate_face(&mini, FaceDef::default(), &mut notes);
    let reasons = LINE_REASONS.with(|r| std::mem::replace(&mut *r.borrow_mut(), saved));
    // The outer translation continues with the same SVar context.
    SVAR_CTX.with(|c| *c.borrow_mut() = ff.svars.clone());
    if let Some(r) = reasons.first() {
        fail(format!("granted trigger: {}", r.2));
        return None;
    }
    match (fd.triggers.len(), fd.lines.first().map(|l| &l.status)) {
        (1, Some(LineStatus::Implemented)) => fd.triggers.into_iter().next(),
        _ => {
            fail("granted trigger (approximated or several)");
            None
        }
    }
}

fn translate_face(ff: &ForgeFace, mut fd: FaceDef, notes: &mut Vec<String>) -> FaceDef {
    SVAR_CTX.with(|c| *c.borrow_mut() = ff.svars.clone());
    let keep_intrinsic: Vec<ManaAbilityDef> = fd.mana_abilities.clone();
    // Start from characteristics only; behavior comes from Forge.
    fd.keywords = KeywordSet::default();
    fd.mana_abilities = keep_intrinsic.into_iter().filter(|_| false).collect();
    fd.statics.clear();
    fd.activated.clear();
    fd.enters_tapped = false;
    fd.enchant = None;
    fd.spell = None;
    fd.triggers.clear();
    fd.cost_reductions.clear();
    fd.pump_per = None;
    fd.etb_plus_counters = 0;
    fd.etb_counters.clear();
    fd.saga_chapters = 0;
    fd.etb_choose = None;
    fd.cant_be_countered = false;
    fd.etb_clone = None;
    fd.etb_clone_mods = None;
    fd.must_attack = false;
    fd.flashback = None;
    fd.alt_costs.clear();
    fd.kx = Default::default();
    let had_cda_note = fd
        .lines
        .iter()
        .any(|l| l.text.starts_with("P/T ") && l.status == LineStatus::Unparsed);
    fd.cda_count = None;
    fd.cda_power_only = false;
    fd.lines.clear();
    let is_spell = fd.type_line.has(CardType::Instant) || fd.type_line.has(CardType::Sorcery);
    for (li, (k, v)) in ff.lines.iter().enumerate() {
        let _ = take_fail();
        let mut p = params(v);
        // "This ability costs {1} less for each ...": the full cost is paid (conservative).
        let reduce_ignored = k == "A" && p.contains_key("AB") && p.remove("ReduceCost").is_some();
        let stripped: String;
        let bf_zone = k == "S"
            && p.get("EffectZone")
                .map(|z| z == "Battlefield")
                .unwrap_or(false);
        let v = if reduce_ignored || bf_zone {
            stripped = v
                .split('|')
                .filter(|part| {
                    let t = part.trim_start();
                    !(t.starts_with("ReduceCost$")
                        || (k == "S" && t.starts_with("EffectZone$ Battlefield")))
                })
                .collect::<Vec<_>>()
                .join("|");
            &stripped
        } else {
            v
        };
        // Self triggers with a property ("whenever this attacks while saddled"): the plain self
        // trigger with an intervening condition on this permanent (not for leave triggers,
        // whose card is no longer on the battlefield).
        if k == "T" {
            if let Some(vc) = p.get("ValidCard").cloned() {
                let props = vc
                    .strip_prefix("Card.Self+")
                    .or_else(|| vc.strip_prefix("Creature.Self+"));
                let leaves = p.get("Origin").map(|o| o == "Battlefield").unwrap_or(false);
                if let Some(props) = props.filter(|pr| {
                    !leaves
                        && !pr.contains("wasCast")
                        && *pr != "kicked"
                        && !p.contains_key("IsPresent")
                        && !p.contains_key("CheckSVar")
                }) {
                    p.insert("SelfProps".into(), props.to_string());
                    p.insert("ValidCard".into(), "Card.Self".into());
                }
            }
        }
        // "Works on the battlefield" is the default for static abilities.
        if k == "S"
            && p.get("EffectZone")
                .map(|z| z == "Battlefield")
                .unwrap_or(false)
        {
            p.remove("EffectZone");
        }
        let mut tx = Tx {
            face: ff,
            targets: vec![],
            notes: vec![],
            multi: 0,
            multi_min: 0,
            multi_x: false,
            parent_target: None,
            roll_svar: None,
            approx: false,
            remembered: false,
            iter_player: false,
            self_trigger: false,
            cast_trigger: false,
            chosen_zone: None,
            block_trigger: false,
            blocker_self: false,
            peeked_one: false,
            remembered_target: false,
        };
        let status: Option<LineStatus> = match k.as_str() {
            "K" => keyword_line(v, &mut fd, &ff.svars),
            "R" => replacement_line(&p, ff, &mut fd),
            "S" => {
                STATIC_NOTE.with(|s| *s.borrow_mut() = None);
                static_line(&p, ff, &mut fd).map(|_| {
                    match STATIC_NOTE.with(|s| s.borrow_mut().take()) {
                        Some(n) => LineStatus::Approximated(n),
                        None => LineStatus::Implemented,
                    }
                })
            }
            "T" if p.get("Mode").map(|s| s == "TapsForMana").unwrap_or(false)
                && p.get("Static").map(|s| s == "True").unwrap_or(false) =>
            {
                (|| {
                    // "Whenever enchanted land is tapped for mana, add an additional {G}."
                    known_or_fail(&p, &["Mode", "ValidCard", "Activator", "Execute", "Static"])?;
                    let vc = p.get("ValidCard")?;
                    let attached = vc == "Card.AttachedBy";
                    let filter = if attached {
                        Selector::default()
                    } else {
                        valid(vc)?
                    };
                    let you_only = match p.get("Activator").map(|s| s.as_str()) {
                        None => false,
                        Some("You") => true,
                        _ => {
                            fail("TapsForMana activator");
                            return None;
                        }
                    };
                    let ep = params(ff.svars.get(p.get("Execute")?)?);
                    if ep.contains_key("SubAbility") {
                        fail("TapsForMana effect");
                        return None;
                    }
                    let extra = match ep.get("DB").map(|s| s.as_str()) {
                        Some("Mana") if ep.get("Amount").map(|a| a == "1").unwrap_or(true) => {
                            match ep.get("Produced").map(|s| s.as_str()) {
                                Some("Chosen") => "chosen".to_string(),
                                Some(x)
                                    if x.split_whitespace()
                                        .all(|l| ManaType::from_letter(l).is_some()) =>
                                {
                                    x.to_string()
                                }
                                _ => {
                                    fail("TapsForMana produced");
                                    return None;
                                }
                            }
                        }
                        Some("ManaReflected")
                            if ep.get("ColorOrType").map(|s| s.as_str()) == Some("Type")
                                && ep.get("ReflectProperty").map(|s| s.as_str())
                                    == Some("Produced") =>
                        {
                            "same".to_string()
                        }
                        _ => {
                            fail("TapsForMana effect");
                            return None;
                        }
                    };
                    fd.statics.push(StaticDef::ManaBoost {
                        attached,
                        filter,
                        you_only,
                        extra,
                    });
                    Some(LineStatus::Implemented)
                })()
            }
            "T" => (|| {
                // Forge bookkeeping triggers (forget remembered cards, clean up) have no game
                // effect here: this engine tracks those links itself.
                if p.get("Static").map(|s| s == "True").unwrap_or(false) {
                    let body = ff.svars.get(p.get("Execute")?)?;
                    let ep = params(body);
                    if matches!(
                        ep.get("DB").map(|s| s.as_str()),
                        Some("Cleanup") | Some("Bookkeeping")
                    ) && !ep.contains_key("SubAbility")
                    {
                        return Some(LineStatus::Implemented);
                    }
                }
                known_or_fail(
                    &p,
                    &[
                        "Mode",
                        "Origin",
                        "Destination",
                        "ValidCard",
                        "Execute",
                        "ValidActivatingPlayer",
                        "Number",
                        "ActivatorThisTurnCast",
                        "AttackingPlayer",
                        "ValidCards",
                        "ActivationLimit",
                        "ValidSource",
                        "ValidTarget",
                        "CombatDamage",
                        "Phase",
                        "ValidPlayer",
                        "OptionalDecider",
                        "IsPresent",
                        "PresentCompare",
                        "PresentDefined",
                        "TargetsValid",
                        "ValidBlocker",
                        "Valiant",
                        "FirstTime",
                        "ValidAttackers",
                        "Alone",
                        "WerewolfTransformCondition",
                        "WerewolfUntransformCondition",
                        "SelfProps",
                        "PresentZone",
                        "CheckSVar",
                        "SVarCompare",
                    ],
                )?;
                let mut cond = condition(&p, ff)?;
                if p.get("ValidCard")
                    .map(|v| v.contains("+wasCast"))
                    .unwrap_or(false)
                {
                    if cond.is_some() {
                        fail("wasCast with another condition");
                        return None;
                    }
                    cond = Some(Condition::WasCast);
                }
                if let Some(props) = p.get("SelfProps") {
                    if cond.is_some() {
                        fail("self property with another condition");
                        return None;
                    }
                    let mut sel = valid(&format!("Card.{props}"))?;
                    sel.self_only = true;
                    cond = Some(Condition::Present {
                        filter: sel,
                        min: 1,
                        max: None,
                    });
                }
                for (k, c) in [
                    (
                        "WerewolfTransformCondition",
                        Condition::SpellsLastTurn {
                            min: 0,
                            max: Some(0),
                            total: true,
                        },
                    ),
                    (
                        "WerewolfUntransformCondition",
                        Condition::SpellsLastTurn {
                            min: 2,
                            max: None,
                            total: false,
                        },
                    ),
                ] {
                    if p.contains_key(k) {
                        if cond.is_some() {
                            fail("werewolf condition with another condition");
                            return None;
                        }
                        cond = Some(c);
                    }
                }
                if let Some(c) = p.get("ActivatorThisTurnCast") {
                    if cond.is_some()
                        || !matches!(
                            p.get("Mode").map(|s| s.as_str()),
                            Some("SpellCast") | Some("SpellCastOrCopy")
                        )
                    {
                        fail("ActivatorThisTurnCast with another condition");
                        return None;
                    }
                    let (op, n) = c.split_at(2);
                    let n: u32 = n.parse().ok()?;
                    let (min, max) = match op {
                        "EQ" => (n, Some(n)),
                        "GE" => (n, None),
                        "LE" => (0, Some(n)),
                        _ => {
                            fail("ActivatorThisTurnCast compare");
                            return None;
                        }
                    };
                    cond = Some(Condition::CasterSpellCount { min, max });
                }
                // "When this enters, if it was kicked": the kicked status becomes a condition.
                let mut p = p.clone();
                if let Some(vc) = p.get("ValidCard").cloned() {
                    if vc.contains("+kicked") {
                        if cond.is_some() {
                            fail("kicked trigger with another condition");
                            return None;
                        }
                        cond = Some(Condition::Kicked);
                        p.insert("ValidCard".into(), vc.replace("+kicked", ""));
                    }
                }
                // "Whenever CARDNAME or another creature ...": split into a self trigger and an other trigger.
                let mut events = vec![];
                match p.get("ValidCard") {
                    Some(vc)
                        if vc.split(',').count() > 1 && vc.split(',').any(|x| x == "Card.Self") =>
                    {
                        let rest: Vec<&str> = vc.split(',').filter(|x| *x != "Card.Self").collect();
                        let mut p1 = p.clone();
                        p1.insert("ValidCard".into(), "Card.Self".into());
                        let mut p2 = p.clone();
                        p2.insert("ValidCard".into(), rest.join(","));
                        events.push(trigger_event(&p1)?);
                        events.push(trigger_event(&p2)?);
                    }
                    _ => events.push(trigger_event(&p)?),
                }
                let ev = events.remove(0);
                if p.get("Mode")
                    .map(|m| m == "DamageDoneOnce")
                    .unwrap_or(false)
                    && matches!(ev, TriggerEvent::Damage { .. })
                {
                    tx.notes.push(
                        "damage from several sources at once triggers once per source".into(),
                    );
                }
                tx.self_trigger = matches!(
                    p.get("ValidCard").map(|s| s.as_str()),
                    Some("Card.Self")
                        | Some("Creature.Self")
                        | Some("Card.Self+Creature")
                        | Some("Card.Self+wasCast")
                        | Some("Card.Self+wasCastByYou")
                        | Some("Creature.Self+wasCast")
                );
                // Triggers whose "triggered card" is a known object: the cast spell, the entering
                // permanent, or the card put into a graveyard from the battlefield.
                tx.block_trigger = p
                    .get("Mode")
                    .map(|m| m == "AttackerBlockedByCreature")
                    .unwrap_or(false)
                    || (p.get("Mode").map(|m| m == "Attacks").unwrap_or(false)
                        && p.contains_key("Alone"));
                tx.blocker_self = tx.block_trigger
                    && p.get("ValidBlocker")
                        .map(|b| b == "Card.Self" || b == "Creature.Self")
                        .unwrap_or(false);
                tx.cast_trigger = !tx.self_trigger
                    && match p.get("Mode").map(|s| s.as_str()) {
                        Some("SpellCast") => !p.contains_key("TargetsValid"),
                        Some("ChangesZone") => matches!(
                            (
                                p.get("Origin").map(|s| s.as_str()),
                                p.get("Destination").map(|s| s.as_str())
                            ),
                            (_, Some("Battlefield")) | (Some("Battlefield"), Some(_))
                        ),
                        _ => false,
                    };
                let exec_body = ff.svars.get(p.get("Execute")?)?;
                let ep = params(exec_body);
                let mut trig_modes: Vec<(Vec<TargetSpec>, Vec<Effect>)> = vec![];
                let mut effs = if ep.get("DB").map(|s| s == "Charm").unwrap_or(false) {
                    // Modal trigger: one mode per choice, chosen when put on the stack.
                    known_or_fail(&ep, &["Choices", "CharmNum", "MinCharmNum"])?;
                    if ep.get("CharmNum").map(|s| s != "1").unwrap_or(false) {
                        fail("modal trigger choose 2+");
                        return None;
                    }
                    for c in ep.get("Choices")?.split(',') {
                        let mut t2 = Tx {
                            face: ff,
                            targets: vec![],
                            notes: vec![],
                            multi: 0,
                            multi_min: 0,
                            multi_x: false,
                            parent_target: None,
                            roll_svar: None,
                            approx: false,
                            remembered: false,
                            iter_player: false,
                            self_trigger: false,
                            cast_trigger: false,
                            chosen_zone: None,
                            block_trigger: false,
                            blocker_self: false,
                            peeked_one: false,
                            remembered_target: false,
                        };
                        let e = t2.effects(ff.svars.get(c.trim())?, 0)?;
                        tx.notes.extend(t2.notes);
                        trig_modes.push((t2.targets, e));
                    }
                    if ep.get("MinCharmNum").map(|s| s == "0").unwrap_or(false) {
                        trig_modes.push((vec![], vec![]));
                    }
                    vec![]
                } else {
                    tx.effects(exec_body, 0)?
                };
                // For triggers about this card or your own permanents, "that player" is you.
                let mine = match &ev {
                    TriggerEvent::EntersSelf
                    | TriggerEvent::DiesSelf
                    | TriggerEvent::AttacksSelf
                    | TriggerEvent::CombatDamageToPlayerSelf
                    | TriggerEvent::UpkeepYours
                    | TriggerEvent::EndStepYours
                    | TriggerEvent::BeginCombatYours
                    | TriggerEvent::LandfallYours
                    | TriggerEvent::AttachedDies
                    | TriggerEvent::AttachedAttacks
                    | TriggerEvent::AttachedCombatDamageToPlayer => true,
                    TriggerEvent::Enters(s)
                    | TriggerEvent::Dies(s)
                    | TriggerEvent::CombatDamageToPlayer(s) => s.controller == Some(Who::You),
                    _ => false,
                };
                if mine {
                    event_player_is_you(&mut effs);
                    for m in trig_modes.iter_mut() {
                        event_player_is_you(&mut m.1);
                    }
                }
                let events_len = events.len();
                if !trig_modes.is_empty() && events_len > 0 {
                    fail("modal trigger with several events");
                    return None;
                }
                for extra in events {
                    let mut e2 = effs.clone();
                    if p.get("OptionalDecider")
                        .map(|s| s == "You")
                        .unwrap_or(false)
                    {
                        e2 = vec![Effect::May { effects: e2 }];
                    }
                    fd.triggers.push(TriggerDef {
                        condition: cond.clone(),
                        event: extra,
                        targets: tx.targets.clone(),
                        effects: e2,
                        text: desc(&p, v),
                        modes: vec![],
                        once_per_turn: false,
                    });
                }
                let mut st = LineStatus::Implemented;
                if p.get("OptionalDecider")
                    .map(|s| s == "You")
                    .unwrap_or(false)
                {
                    effs = vec![Effect::May { effects: effs }];
                }
                if effs.iter().any(|e| matches!(e, Effect::May { .. })) {
                    st = LineStatus::Approximated(
                        "optional ('you may') effects are always performed".into(),
                    );
                }
                fd.triggers.push(TriggerDef {
                    condition: cond,
                    event: ev,
                    targets: tx.targets.clone(),
                    effects: effs,
                    text: desc(&p, v),
                    modes: trig_modes,
                    once_per_turn: p.get("ActivationLimit").map(|s| s == "1").unwrap_or(false)
                        || p.contains_key("Valiant")
                        || p.contains_key("FirstTime"),
                });
                Some(st)
            })(),
            "A" => (|| {
                if p.contains_key("SP") {
                    if !is_spell
                        && p.get("SP").map(|s| s.as_str()) == Some("Attach")
                        && fd.type_line.has_sub("Aura")
                    {
                        // How Forge casts an Aura; our engine casts Auras from the Enchant keyword.
                        return if fd.enchant.is_some()
                            || ff
                                .lines
                                .iter()
                                .any(|(k, v)| k == "K" && v.starts_with("Enchant"))
                        {
                            Some(LineStatus::Implemented)
                        } else {
                            None
                        };
                    }
                    if !is_spell {
                        fail(format!(
                            "permanent spell ability SP {}",
                            p.get("SP").cloned().unwrap_or_default()
                        ));
                        return None; // permanent spells' A:SP lines (auras etc.) handled elsewhere
                    }
                    if let Some(cs) = p.get("Cost") {
                        if let Some(ec) = spell_extra_cost(cs, &mut tx.notes)? {
                            fd.extra_cost = Some(ec);
                        }
                    }
                    if p.get("SP").map(|s| s.as_str()) == Some("Charm") {
                        known_or_fail(
                            &p,
                            &[
                                "Choices",
                                "CharmNum",
                                "MinCharmNum",
                                "AdditionalDescription",
                            ],
                        )?;
                        // "If you control a commander as you cast this spell, you may choose
                        // both": CharmNum$ Count$Compare Y GE1.2.1 with Y counting commanders.
                        let mut both_if: Option<Condition> = None;
                        let mut p = p.clone();
                        if let Some(cn) = p.get("CharmNum").cloned() {
                            if let Some(rest) = cn.strip_prefix("Count$Compare ") {
                                let mut it = rest.split_whitespace();
                                let (y, cmp) = (it.next()?, it.next()?);
                                let ysv = ff.svars.get(y)?;
                                if cmp != "GE1.2.1" || !ysv.starts_with("Count$Valid ") {
                                    fail("charm count condition");
                                    return None;
                                }
                                both_if = Some(Condition::Present {
                                    filter: valid(ysv.trim_start_matches("Count$Valid "))?,
                                    min: 1,
                                    max: None,
                                });
                                p.insert("CharmNum".into(), "2".into());
                            }
                        }
                        let num: usize = p
                            .get("CharmNum")
                            .map(|s| s.parse().ok())
                            .unwrap_or(Some(1))?;
                        let min: usize = p
                            .get("MinCharmNum")
                            .map(|s| s.parse().ok())
                            .unwrap_or(Some(num))?;
                        if num > 2 {
                            fail("charm choose 3+");
                            return None;
                        }
                        let mut single = vec![];
                        for c in p.get("Choices")?.split(',') {
                            let mut t2 = Tx {
                                face: ff,
                                targets: vec![],
                                notes: vec![],
                                multi: 0,
                                multi_min: 0,
                                multi_x: false,
                                parent_target: None,
                                roll_svar: None,
                                approx: false,
                                remembered: false,
                                iter_player: false,
                                self_trigger: false,
                                cast_trigger: false,
                                chosen_zone: None,
                                block_trigger: false,
                                blocker_self: false,
                                peeked_one: false,
                                remembered_target: false,
                            };
                            let e = t2.effects(ff.svars.get(c)?, 0)?;
                            single.push((t2.targets, e));
                        }
                        // Each chosen combination becomes one mode (targets concatenated).
                        let mut modes = vec![];
                        if min <= 1 {
                            modes.extend(single.iter().cloned());
                        }
                        if num == 2 {
                            for i in 0..single.len() {
                                for j in i + 1..single.len() {
                                    let mut t = single[i].0.clone();
                                    let mut e = single[i].1.clone();
                                    let mut e2 = single[j].1.clone();
                                    offset_targets(&mut e2, t.len() as u8);
                                    t.extend(single[j].0.clone());
                                    let first = e.clone();
                                    e.append(&mut e2);
                                    if let Some(c) = &both_if {
                                        // Both only when the condition holds as it resolves;
                                        // otherwise just the first mode.
                                        e = vec![Effect::If {
                                            condition: c.clone(),
                                            effects: e,
                                            otherwise: first,
                                        }];
                                    }
                                    modes.push((t, e));
                                }
                            }
                        }
                        fd.spell = Some(SpellDef {
                            targets: vec![],
                            effects: vec![],
                            modes,
                            choose: num as u32,
                        });
                        if both_if.is_some() {
                            return Some(LineStatus::Approximated(
                                "'choose both if you control a commander' is checked as the spell resolves".into(),
                            ));
                        }
                        return Some(LineStatus::Implemented);
                    }
                    // Parameters are validated per API inside `effects`.
                    let effs = tx.effects(v, 0)?;
                    let sp = fd.spell.get_or_insert(SpellDef {
                        targets: vec![],
                        effects: vec![],
                        modes: vec![],
                        choose: 0,
                    });
                    let off = sp.targets.len() as u8;
                    let mut effs = effs;
                    offset_targets(&mut effs, off);
                    sp.targets.extend(tx.targets.clone());
                    sp.effects.extend(effs);
                    return Some(LineStatus::Implemented);
                }
                if p.get("AB").map(|s| s.as_str()) == Some("ManaReflected") {
                    // "Add one mana of any color that a land an opponent controls could produce."
                    let lands = match (
                        p.get("Valid").map(|s| s.as_str()),
                        p.get("ReflectProperty").map(|s| s.as_str()),
                    ) {
                        (Some(v), Some("Produce")) if v.starts_with("Land") => valid(v)?,
                        _ => {
                            fail("api ManaReflected");
                            return None;
                        }
                    };
                    let colorless = match p.get("ColorOrType").map(|s| s.as_str()) {
                        Some("Color") => false,
                        Some("Type") => true,
                        _ => {
                            fail("api ManaReflected");
                            return None;
                        }
                    };
                    let mut q = p.clone();
                    for k in ["AB", "Valid", "ReflectProperty", "ColorOrType"] {
                        q.remove(k);
                    }
                    q.insert("AB".into(), "Mana".into());
                    q.insert("Produced".into(), "Any".into());
                    let (mut m, note) = mana_ability(&q, ff)?;
                    m.prod = ManaProd::Reflect { lands, colorless };
                    fd.mana_abilities.push(m);
                    return Some(
                        note.map(LineStatus::Approximated)
                            .unwrap_or(LineStatus::Implemented),
                    );
                }
                if p.get("AB").map(|s| s.as_str()) == Some("Mana") {
                    let (m, note) = mana_ability(&p, ff)?;
                    fd.mana_abilities.push(m);
                    return Some(
                        note.map(LineStatus::Approximated)
                            .unwrap_or(LineStatus::Implemented),
                    );
                }
                if p.contains_key("Planeswalker")
                    && !p
                        .get("Cost")
                        .map(|c| c.contains("/LOYALTY>"))
                        .unwrap_or(false)
                {
                    fail("planeswalker ability without loyalty cost");
                    return None;
                }
                let cost = cost_def(p.get("Cost")?)?;
                let zone = match p.get("ActivationZone").map(|s| s.as_str()) {
                    None => AbilityZone::Battlefield,
                    Some("Hand") => AbilityZone::Hand,
                    Some("Graveyard") => AbilityZone::Graveyard,
                    Some(z) => {
                        fail(format!("activation zone {z}"));
                        return None;
                    }
                };
                let mut cost = cost;
                if p.get("PlayerTurn").map(|s| s == "True").unwrap_or(false) {
                    cost.activate_if = Some(Condition::YourTurn);
                }
                if p.contains_key("IsPresent") {
                    let mut q: BTreeMap<String, String> = BTreeMap::new();
                    for k in ["IsPresent", "PresentCompare"] {
                        if let Some(v) = p.get(k) {
                            q.insert(k.to_string(), v.clone());
                        }
                    }
                    if cost.activate_if.is_some() {
                        fail("several activation restrictions");
                        return None;
                    }
                    cost.activate_if = condition(&q, ff)?;
                }
                if p.contains_key("CheckSVar") {
                    let mut q: BTreeMap<String, String> = BTreeMap::new();
                    for k in ["CheckSVar", "SVarCompare"] {
                        if let Some(v) = p.get(k) {
                            q.insert(k.to_string(), v.clone());
                        }
                    }
                    cost.activate_if = condition(&q, ff)?;
                }
                if let Some(ph) = p.get("ActivationPhases") {
                    let step = |n: &str| -> Option<Step> {
                        Some(match n.trim() {
                            "Upkeep" => Step::Upkeep,
                            "Draw" => Step::Draw,
                            "Main1" => Step::Main1,
                            "BeginCombat" => Step::BeginCombat,
                            "Declare Attackers" => Step::DeclareAttackers,
                            "Declare Blockers" => Step::DeclareBlockers,
                            "FirstStrikeDamage" | "Combat Damage" => Step::CombatDamage,
                            "EndCombat" => Step::EndCombat,
                            "Main2" => Step::Main2,
                            "End of Turn" => Step::End,
                            "Cleanup" => Step::Cleanup,
                            _ => return None,
                        })
                    };
                    for part in ph.split(',') {
                        let (lo, hi) = part.split_once("->").unwrap_or((part, part));
                        match (step(lo), step(hi)) {
                            (Some(a), Some(b)) => cost.steps.push((a, b)),
                            _ => {
                                fail(format!("activation phase {part}"));
                                return None;
                            }
                        }
                    }
                }
                if let Some(l) = p.get("ActivationLimit") {
                    cost.per_turn_limit = Some(l.parse().ok().or_else(|| {
                        fail("ActivationLimit (variable)");
                        None
                    })?);
                }
                if p.get("AB").map(|s| s.as_str()) == Some("Charm") {
                    // "Choose one" activated ability: one ability per mode (the mode is chosen on
                    // activation, so this is exact).
                    known_or_fail(
                        &p,
                        &[
                            "Choices",
                            "CharmNum",
                            "ActivationLimit",
                            "SorcerySpeed",
                            "Planeswalker",
                        ],
                    )?;
                    if p.get("CharmNum").map(|s| s != "1").unwrap_or(false) {
                        fail("charm ability choose 2+");
                        return None;
                    }
                    let sorcery = p.get("SorcerySpeed").map(|s| s == "True").unwrap_or(false)
                        || cost.loyalty.is_some();
                    let mut abilities = vec![];
                    for c in p.get("Choices")?.split(',') {
                        let mut t2 = Tx {
                            face: ff,
                            targets: vec![],
                            notes: vec![],
                            multi: 0,
                            multi_min: 0,
                            multi_x: false,
                            parent_target: None,
                            roll_svar: None,
                            approx: false,
                            remembered: false,
                            iter_player: false,
                            self_trigger: false,
                            cast_trigger: false,
                            chosen_zone: None,
                            block_trigger: false,
                            blocker_self: false,
                            peeked_one: false,
                            remembered_target: false,
                        };
                        let body = ff.svars.get(c)?;
                        let e = t2.effects(body, 0)?;
                        let bp = params(body);
                        abilities.push(ActivatedDef::Ability(AbilityDef {
                            cost: cost.clone(),
                            sorcery_speed: sorcery,
                            zone: zone.clone(),
                            targets: t2.targets,
                            effects: e,
                            text: format!("{} — {}", desc(&p, v), desc(&bp, body)),
                        }));
                        tx.notes.extend(t2.notes);
                    }
                    fd.activated.extend(abilities);
                    return Some(LineStatus::Implemented);
                }
                let effs = tx.effects(v, 0)?;
                let approx = cost.sacrifice_other.is_some() || cost.discard_cards > 0;
                let sorcery = p.get("SorcerySpeed").map(|s| s == "True").unwrap_or(false)
                    || cost.loyalty.is_some();
                fd.activated.push(ActivatedDef::Ability(AbilityDef {
                    cost,
                    sorcery_speed: sorcery,
                    zone,
                    targets: tx.targets.clone(),
                    effects: effs,
                    text: desc(&p, v),
                }));
                Some(if approx {
                    LineStatus::Approximated("which permanents/cards pay the cost is chosen by a fixed rule (least valuable first)".into())
                } else {
                    LineStatus::Implemented
                })
            })(),
            _ => None,
        };
        if reduce_ignored {
            tx.notes
                .push("the ability's cost reduction is ignored (the full cost is paid)".into());
        }
        let status = match status {
            Some(LineStatus::Implemented) if tx.approx || !tx.notes.is_empty() => {
                Some(LineStatus::Approximated(tx.notes.join("; ")))
            }
            other => other,
        };
        notes.extend(tx.notes);
        if status.is_none() {
            let why = take_fail().unwrap_or_else(|| {
                // Name the API / mode so the gap report can rank what to implement next.
                let p = params(v);
                let api = ["AB", "SP", "DB", "Mode", "Event"]
                    .iter()
                    .find_map(|a| p.get(*a).cloned());
                match (k.as_str(), api) {
                    ("K", _) => format!("unhandled K {}", v.split(':').next().unwrap_or("")),
                    (_, Some(a)) => format!("unhandled {k} {a}"),
                    _ => format!("unhandled {k}"),
                }
            });
            let fi = FACE_INDEX.with(|f| *f.borrow());
            LINE_REASONS.with(|r| r.borrow_mut().push((fi, li, why)));
        }
        let text = if k == "K" { v.clone() } else { desc(&p, v) };
        fd.lines.push(LineReport {
            text,
            status: status.unwrap_or(LineStatus::Unparsed),
        });
    }
    // "Whenever this becomes tapped, it deals N damage to you" on lands: modeled as a life cost.
    for (li, (k, v)) in ff.lines.iter().enumerate() {
        if k != "T" {
            continue;
        }
        let p = params(v);
        if p.get("Mode").map(|s| s.as_str()) == Some("Taps")
            && p.get("ValidCard").map(|s| s.as_str()) == Some("Card.Self")
        {
            let sv = p
                .get("Execute")
                .and_then(|e| ff.svars.get(e))
                .map(|b| params(b));
            if let Some(sv) = sv {
                let dmg: Option<u32> = sv.get("NumDmg").and_then(|n| n.parse().ok());
                if sv.get("DB").map(|s| s.as_str()) == Some("DealDamage")
                    && sv.get("Defined").map(|s| s.as_str()) == Some("You")
                    && dmg.is_some()
                    && sv.len() <= 3
                {
                    for m in fd.mana_abilities.iter_mut().filter(|m| m.tap) {
                        m.life += dmg.unwrap();
                    }
                    if let Some(l) = fd.lines.get_mut(li) {
                        l.status = LineStatus::Approximated(
                            "damage when tapped modeled as a life cost of its mana abilities"
                                .into(),
                        );
                    }
                    LINE_REASONS.with(|r| r.borrow_mut().retain(|x| x.1 != li));
                }
            }
        }
    }
    // Overload: derive the "each" version of the targeted spell; inert if it cannot be derived.
    for i in 0..fd.alt_costs.len() {
        if fd.alt_costs[i].label == "overload" {
            match fd.spell.as_ref().and_then(overload) {
                Some(sp) => fd.alt_costs[i].spell = Some(sp),
                None => {
                    if let Some(l) = fd.lines.iter_mut().find(|l| l.text.starts_with("Overload")) {
                        l.status = LineStatus::Unparsed;
                    }
                }
            }
        }
    }
    fd.alt_costs
        .retain(|a| a.label != "overload" || a.spell.is_some());
    if had_cda_note && fd.cda_count.is_none() {
        fd.lines.push(LineReport {
            text: "P/T characteristic-defining ability".into(),
            status: LineStatus::Unparsed,
        });
    }
    fd
}

/// Translate a Forge script for `card`. Returns None if the script does not match the card.
pub fn translate(card: &Card, script: &str) -> Option<CardDef> {
    LINE_REASONS.with(|r| r.borrow_mut().clear());
    let fc = parse_script(script);
    if fc
        .faces
        .first()
        .map(|f| f.name != card.faces[0].name && f.name != card.name)
        .unwrap_or(true)
    {
        return None;
    }
    // Characteristics and intrinsic mana from basic land types come from the parser's def.
    let base = crate::behavior::compile(card);
    let mut notes: Vec<String> = vec![];
    let mut faces = vec![];
    for (i, bf) in base.faces.iter().enumerate() {
        let intrinsic: Vec<ManaAbilityDef> = if bf.type_line.has(CardType::Land)
            && mtg_cards::Color::ALL
                .iter()
                .any(|c| bf.type_line.has_sub(c.basic_land_type()))
        {
            bf.mana_abilities.first().cloned().into_iter().collect()
        } else {
            vec![]
        };
        FACE_INDEX.with(|f| *f.borrow_mut() = i);
        let mut fd = match fc.faces.get(i) {
            Some(ff) => translate_face(ff, bf.clone(), &mut notes),
            None => bf.clone(),
        };
        // Basic land types grant mana abilities that Forge does not script explicitly.
        for m in intrinsic {
            if !fd.mana_abilities.contains(&m) {
                fd.mana_abilities.insert(0, m);
            }
        }
        faces.push(fd);
    }
    let mut d = CardDef {
        faces,
        notes,
        script: FORGE_TRANSLATOR_VERSION.into(),
        ..base
    };
    d.tier = crate::behavior::tier_of(&d.faces, &mut d.notes, card, 0);
    Some(d)
}
