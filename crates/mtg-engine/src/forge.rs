//! Forge card-script translator (Forge is GPL-3.0; see NOTICE). Reads Forge `cardsfolder`
//! scripts and translates abilities into our DSL. Translation is whitelist-based: any Forge
//! parameter or API we do not understand leaves that ability inert (never guessed).
//!
//! The Scryfall card stays authoritative for names, costs, types and P/T; Forge supplies behavior.
use crate::behavior::*;
use crate::mana::{ManaType, ManaTypeSet};
use crate::script::*;
use crate::state::CounterKind;
use mtg_cards::{Card, CardType, ManaCost};
use std::collections::BTreeMap;

pub const FORGE_TRANSLATOR_VERSION: &str = "forge-v1";

thread_local! {
    /// First reason the current line failed to translate (diagnostics only).
    pub static FAIL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn fail(reason: impl Into<String>) {
    FAIL.with(|f| {
        let mut f = f.borrow_mut();
        if f.is_none() {
            *f = Some(reason.into());
        }
    });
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
    let mut card = ForgeCard { faces: vec![ForgeFace::default()] };
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line == "ALTERNATE" {
            card.faces.push(ForgeFace::default());
            continue;
        }
        let Some((k, v)) = line.split_once(':') else { continue };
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
    "SpellDescription", "StackDescription", "TriggerDescription", "Description", "AILogic", "AITgts", "TgtPrompt", "SelectPrompt", "PrecostDesc", "CostDesc", "IsCurse", "ChangeTypeDesc", "Reveal",
    "NoLooking", "AIPreference", "AITgtOwnCards", "AIManaPref", "ShowCurrentCard", "Secondary", "TriggerZones", "SpellDescriptionPrefix", "AITargetCheck", "AnnounceType", "ReplacementResult", "Mandatory",
    "Planeswalker", "Ultimate", "AmountDesc", "DamageDesc", "TokenOwner", "SVars", "PlayerTurnLimit",
];

struct Tx<'a> {
    face: &'a ForgeFace,
    targets: Vec<TargetSpec>,
    notes: Vec<String>,
}

fn known_or_fail(p: &BTreeMap<String, String>, allowed: &[&str]) -> Option<()> {
    for k in p.keys() {
        if !allowed.contains(&k.as_str()) && !IGNORED.contains(&k.as_str()) && k != "AB" && k != "SP" && k != "DB" && k != "SubAbility" && k != "Cost" {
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
pub static KNOWN_SUBTYPES: std::sync::OnceLock<std::collections::BTreeSet<String>> = std::sync::OnceLock::new();

fn is_subtype(w: &str) -> bool {
    KNOWN_SUBTYPES.get().map(|s| s.contains(w)).unwrap_or(false)
}

/// Forge "Valid" expression -> selector, e.g. "Creature.Artifact+Other+YouCtrl", "Artifact,Enchantment".
pub fn valid(expr: &str) -> Option<Selector> {
    let r = valid_inner(expr);
    if r.is_none() {
        let prop = expr.split(['.', '+', ',']).find(|p| !p.is_empty() && ctype(p).is_none() && !is_subtype(p) && !["YouCtrl", "OppCtrl", "Other", "StrictlyOther", "Basic", "token", "nonToken", "untapped", "tapped", "YouOwn", "OppOwn"].contains(p)).unwrap_or(expr);
        fail(format!("valid {prop}"));
    }
    r
}

fn valid_inner(expr: &str) -> Option<Selector> {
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
    for p in props_seen.unwrap_or_default().split('+').filter(|p| !p.is_empty()) {
        let p = match p.strip_prefix('!') {
            Some("token") => "nonToken",
            Some("Token") => "nonToken",
            Some(x) if ctype(x).flatten().is_some() => {
                sel.not_types.push(ctype(x).flatten().unwrap());
                continue;
            }
            Some(_) => return None,
            None => p,
        };
        match p {
            "YouCtrl" | "YouOwn" => sel.controller = Some(Who::You),
            "OppCtrl" | "OppOwn" => sel.controller = Some(Who::Opponents),
            "Other" | "StrictlyOther" => sel.other = true,
            "Basic" => sel.basic = true,
            "token" => sel.token = Some(true),
            "nonToken" => sel.token = Some(false),
            "untapped" => sel.tapped = Some(false),
            "tapped" => sel.tapped = Some(true),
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
        let Some(s) = s else { return Some(Amount::N(default)) };
        if let Ok(n) = s.parse() {
            return Some(Amount::N(n));
        }
        let Some(sv) = self.face.svars.get(s.as_str()) else {
            fail(format!("amount {s}"));
            return None;
        };
        if sv == "Count$xPaid" {
            return Some(Amount::X);
        }
        if let Some(v) = sv.strip_prefix("Count$Valid ") {
            return Some(Amount::Count(valid(v)?));
        }
        if let Some(n) = sv.strip_prefix("Number$") {
            return n.parse().ok().map(Amount::N);
        }
        fail(format!("amount {}", sv.split([' ', '/']).next().unwrap_or(sv)));
        None
    }

    fn add_target(&mut self, p: &BTreeMap<String, String>) -> Option<Option<u8>> {
        let Some(vt) = p.get("ValidTgts") else { return Some(None) };
        let min = p.get("TargetMin").map(|s| s.as_str()).unwrap_or("1");
        let max = p.get("TargetMax").map(|s| s.as_str()).unwrap_or("1");
        if max != "1" {
            fail("multiple targets");
            return None;
        }
        let optional = min == "0";
        let spec = if p.get("TargetType").map(|s| s == "Spell").unwrap_or(false) {
            TargetSpec { kind: TargetKind::Spell, filter: valid(vt)?, optional }
        } else if p.get("TgtZone").map(|s| s == "Graveyard").unwrap_or(false) {
            TargetSpec { kind: TargetKind::GraveyardCard, filter: valid(vt)?, optional }
        } else if p.contains_key("TgtZone") || p.contains_key("TargetType") {
            return None;
        } else {
            match vt.as_str() {
                "Any" => TargetSpec { kind: TargetKind::AnyTarget, filter: Selector::default(), optional },
                "Player" => TargetSpec { kind: TargetKind::Player, filter: Selector::default(), optional },
                "Opponent" => TargetSpec { kind: TargetKind::Opponent, filter: Selector::default(), optional },
                v if v.contains("Player") || v.contains("Opponent") => {
                    // "Creature,Player": damage-style mixed targets.
                    let objs: Vec<&str> = v.split(',').filter(|x| !x.starts_with("Player") && !x.starts_with("Opponent")).collect();
                    if objs.iter().all(|o| matches!(*o, "Creature" | "Planeswalker" | "Battle")) {
                        TargetSpec { kind: TargetKind::AnyTarget, filter: Selector::default(), optional }
                    } else {
                        return None;
                    }
                }
                v => TargetSpec { kind: TargetKind::Permanent, filter: valid(v)?, optional },
            }
        };
        self.targets.push(spec);
        Some(Some((self.targets.len() - 1) as u8))
    }

    fn player(&self, p: &BTreeMap<String, String>, tgt: Option<u8>) -> Option<PlayerRef> {
        if let Some(t) = tgt {
            return Some(PlayerRef::Target(t));
        }
        Some(match p.get("Defined").map(|s| s.as_str()).unwrap_or("You") {
            "You" => PlayerRef::You,
            "Player.Opponent" | "Opponent" => PlayerRef::EachOpponent,
            "Player" => PlayerRef::EachPlayer,
            "TargetedPlayer" | "TargetedController" | "Targeted" => PlayerRef::Target(self.targets.len().checked_sub(1)? as u8),
            _ => return None,
        })
    }

    fn obj(&self, p: &BTreeMap<String, String>, tgt: Option<u8>) -> Option<ObjRef> {
        if let Some(t) = tgt {
            return Some(ObjRef::Target(t));
        }
        Some(match p.get("Defined").map(|s| s.as_str()).unwrap_or("Self") {
            "Self" => ObjRef::This,
            "Enchanted" | "Equipped" => ObjRef::Attached,
            "Targeted" => ObjRef::Target(self.targets.len().checked_sub(1)? as u8),
            _ => return None,
        })
    }

    /// Translate an API call and its SubAbility chain.
    fn effects(&mut self, body: &str, depth: u32) -> Option<Vec<Effect>> {
        if depth > 8 {
            return None;
        }
        let p = params(body);
        let api = p.get("AB").or(p.get("SP")).or(p.get("DB"))?.clone();
        let mut out = vec![];
        let tgt;
        macro_rules! allow {
            ($($k:expr),*) => { known_or_fail(&p, &[$($k,)* "ValidTgts", "TargetMin", "TargetMax", "Defined", "OptionalDecider", "ActivationZone", "SorcerySpeed", "TgtZone", "TargetType"])? };
        }
        match api.as_str() {
            "Draw" => {
                allow!("NumCards");
                tgt = self.add_target(&p)?;
                out.push(Effect::Draw { who: self.player(&p, tgt)?, n: self.amount(p.get("NumCards"), 1)? });
            }
            "GainLife" => {
                allow!("LifeAmount");
                tgt = self.add_target(&p)?;
                out.push(Effect::GainLife { who: self.player(&p, tgt)?, n: self.amount(p.get("LifeAmount"), 1)? });
            }
            "LoseLife" => {
                allow!("LifeAmount");
                tgt = self.add_target(&p)?;
                out.push(Effect::LoseLife { who: self.player(&p, tgt)?, n: self.amount(p.get("LifeAmount"), 1)? });
            }
            "DealDamage" => {
                allow!("NumDmg");
                tgt = self.add_target(&p)?;
                let n = self.amount(p.get("NumDmg"), 1)?;
                match tgt {
                    Some(t) => out.push(Effect::DamageTarget { target: t, n }),
                    None => out.push(Effect::DamagePlayers { who: self.player(&p, None)?, n }),
                }
            }
            "DamageAll" => {
                allow!("NumDmg", "ValidCards", "ValidPlayers");
                let n = self.amount(p.get("NumDmg"), 1)?;
                if let Some(vc) = p.get("ValidCards") {
                    out.push(Effect::DamageEach { filter: valid(vc)?, n: n.clone() });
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
                out.push(Effect::Destroy { what: self.obj(&p, tgt)? });
            }
            "DestroyAll" => {
                allow!("ValidCards", "NoRegen");
                out.push(Effect::Destroy { what: ObjRef::Each(valid(p.get("ValidCards")?)?) });
            }
            "Tap" | "Untap" => {
                allow!();
                tgt = self.add_target(&p)?;
                let what = self.obj(&p, tgt)?;
                out.push(if api == "Tap" { Effect::Tap { what } } else { Effect::Untap { what } });
            }
            "UntapAll" | "TapAll" => {
                allow!("ValidCards");
                let what = ObjRef::Each(valid(p.get("ValidCards")?)?);
                out.push(if api == "TapAll" { Effect::Tap { what } } else { Effect::Untap { what } });
            }
            "Counter" => {
                allow!();
                let t = self.add_target(&p)?.or_else(|| None)?;
                out.push(Effect::CounterSpell { target: t });
            }
            "Mill" => {
                allow!("NumCards");
                tgt = self.add_target(&p)?;
                out.push(Effect::Mill { who: self.player(&p, tgt)?, n: self.amount(p.get("NumCards"), 1)? });
            }
            "Scry" => {
                allow!("ScryNum");
                out.push(Effect::Scry { n: p.get("ScryNum").map(|s| s.parse().ok()).unwrap_or(Some(1))? });
            }
            "Surveil" => {
                allow!("Amount");
                out.push(Effect::Surveil { n: p.get("Amount").map(|s| s.parse().ok()).unwrap_or(Some(1))? });
            }
            "Discard" => {
                allow!("NumCards", "Mode");
                if p.get("Mode").map(|m| m != "TgtChoose").unwrap_or(false) {
                    return None;
                }
                tgt = self.add_target(&p)?;
                out.push(Effect::Discard { who: self.player(&p, tgt)?, n: self.amount(p.get("NumCards"), 1)? });
            }
            "Sacrifice" => {
                allow!("SacValid", "Amount");
                tgt = self.add_target(&p)?;
                let sv = p.get("SacValid").map(|s| s.as_str()).unwrap_or("Card.Self");
                if sv == "Card.Self" || sv == "Self" {
                    return None; // self-sacrifice as an effect is not a DSL primitive yet
                }
                out.push(Effect::Sacrifice { who: self.player(&p, tgt)?, filter: valid(sv)?, n: self.amount(p.get("Amount"), 1)? });
            }
            "PutCounter" if p.get("CounterType").map(|s| s != "P1P1" && s != "M1M1" && s != "LOYALTY").unwrap_or(false) => {
                allow!("CounterType", "CounterNum");
                tgt = self.add_target(&p)?;
                out.push(Effect::AddNamedCounters { what: self.obj(&p, tgt)?, counter: p.get("CounterType")?.to_lowercase(), n: self.amount(p.get("CounterNum"), 1)? });
            }
            "PutCounter" => {
                allow!("CounterType", "CounterNum");
                if p.get("CounterType").map(|s| s.as_str()) != Some("P1P1") {
                    fail(format!("counter type {}", p.get("CounterType").cloned().unwrap_or_default()));
                    return None;
                }
                tgt = self.add_target(&p)?;
                out.push(Effect::AddCounters { what: self.obj(&p, tgt)?, kind: CounterKind::PlusOne, n: self.amount(p.get("CounterNum"), 1)? });
            }
            "PutCounterAll" => {
                allow!("CounterType", "CounterNum", "ValidCards");
                if p.get("CounterType").map(|s| s.as_str()) != Some("P1P1") {
                    return None;
                }
                out.push(Effect::AddCounters { what: ObjRef::Each(valid(p.get("ValidCards")?)?), kind: CounterKind::PlusOne, n: self.amount(p.get("CounterNum"), 1)? });
            }
            "Pump" | "PumpAll" => {
                allow!("NumAtt", "NumDef", "KW", "ValidCards");
                let num = |k: &str| -> Option<i32> { p.get(k).map(|s| s.trim_start_matches('+').parse().ok()).unwrap_or(Some(0)) };
                let mut kws = vec![];
                if let Some(k) = p.get("KW") {
                    for w in k.split(" & ") {
                        kws.push(Keyword::parse(w)?);
                    }
                }
                let what = if api == "PumpAll" {
                    ObjRef::Each(valid(p.get("ValidCards")?)?)
                } else {
                    tgt = self.add_target(&p)?;
                    self.obj(&p, tgt)?
                };
                out.push(Effect::Pump { what, power: num("NumAtt")?, toughness: num("NumDef")?, keywords: kws });
            }
            "Token" => {
                allow!("TokenScript", "TokenAmount", "TokenTapped");
                let n = self.amount(p.get("TokenAmount"), 1)?;
                for script in p.get("TokenScript")?.split(',') {
                    let spec = token_spec(script)?;
                    out.push(Effect::CreateToken { token: spec, n: n.clone(), tapped: p.get("TokenTapped").map(|s| s == "True").unwrap_or(false) });
                }
            }
            "ChangeZone" => {
                allow!("Origin", "Destination", "ChangeType", "ChangeNum", "Tapped", "Shuffle", "Hidden", "Reorder", "LibraryPosition");
                let origin = p.get("Origin")?.as_str();
                let dest = p.get("Destination")?.as_str();
                if origin == "Battlefield" && dest == "Hand" && p.contains_key("ChangeType") && !p.contains_key("ValidTgts") {
                    // "Return a land you control to its owner's hand" (you choose).
                    let filter = valid(p.get("ChangeType")?)?;
                    if filter.controller != Some(Who::You) {
                        fail("ChangeZone hidden bounce of non-own permanents");
                        return None;
                    }
                    out.push(Effect::ReturnChosen { filter, n: p.get("ChangeNum").map(|s| s.parse().ok()).unwrap_or(Some(1))? });
                } else if origin == "Library" && p.contains_key("ChangeType") {
                    let filter = valid(p.get("ChangeType")?)?;
                    let n: u32 = p.get("ChangeNum").map(|s| s.parse().ok()).unwrap_or(Some(1))?;
                    let to = match (dest, p.get("LibraryPosition").map(|s| s.as_str())) {
                        ("Hand", None) => SearchDest::Hand,
                        ("Battlefield", None) => SearchDest::Battlefield { tapped: p.get("Tapped").map(|s| s == "True").unwrap_or(false) },
                        ("Library", Some("0")) if n == 1 => SearchDest::LibraryTop,
                        _ => {
                            fail(format!("search destination {dest}"));
                            return None;
                        }
                    };
                    out.push(Effect::Search { filter, n, to });
                } else if p.contains_key("ValidTgts") && !p.contains_key("ChangeType") {
                    match (origin, dest) {
                        ("Battlefield", "Exile") => {
                            tgt = self.add_target(&p)?;
                            out.push(Effect::Exile { what: self.obj(&p, tgt)? });
                        }
                        ("Battlefield", "Hand") => {
                            tgt = self.add_target(&p)?;
                            out.push(Effect::Bounce { what: self.obj(&p, tgt)? });
                        }
                        ("Graveyard", "Hand") | ("Graveyard", "Battlefield") => {
                            let mut q = p.clone();
                            q.insert("TgtZone".into(), "Graveyard".into());
                            let t = self.add_target(&q)??;
                            let to = if dest == "Hand" { SearchDest::Hand } else { SearchDest::Battlefield { tapped: false } };
                            out.push(Effect::ReturnFromGraveyard { target: t, to });
                        }
                        _ => return None,
                    }
                } else if origin == "Hand" && dest == "Library" && !p.contains_key("ValidTgts") && !p.contains_key("ChangeType") && p.get("Defined").is_none() {
                    // Brainstorm-style: put N cards from your hand on top.
                    out.push(Effect::PutFromHandOnTop { n: p.get("ChangeNum").map(|s| s.parse().ok()).unwrap_or(Some(1))? });
                } else if origin == "Hand" && dest == "Battlefield" && p.get("ChangeType").map(|s| s == "Land").unwrap_or(false) {
                    out.push(Effect::PutLandFromHand { tapped: p.get("Tapped").map(|s| s == "True").unwrap_or(false) });
                } else {
                    return None;
                }
            }
            "ChangeZoneAll" => {
                allow!("Origin", "Destination", "ChangeType");
                if p.get("Origin")? != "Battlefield" {
                    return None;
                }
                let what = ObjRef::Each(valid(p.get("ChangeType")?)?);
                out.push(match p.get("Destination")?.as_str() {
                    "Exile" => Effect::Exile { what },
                    "Hand" => Effect::Bounce { what },
                    _ => return None,
                });
            }
            "Mana" => {
                // Rituals: "SP$ Mana | Produced$ R | Amount$ 3"
                allow!("Produced", "Amount");
                let n: u32 = p.get("Amount").map(|s| s.parse().ok()).unwrap_or(Some(1))?;
                let prod = p.get("Produced")?;
                if prod == "Any" {
                    out.push(Effect::AddMana { produce: vec![], any_color: n });
                } else {
                    let mut v = vec![];
                    for t in prod.split_whitespace() {
                        v.push(ManaType::from_letter(t)?);
                    }
                    let mut all = vec![];
                    for _ in 0..n {
                        all.extend(v.iter().copied());
                    }
                    out.push(Effect::AddMana { produce: all, any_color: 0 });
                }
            }
            "Dig" => {
                allow!("DigNum", "ChangeNum", "ChangeValid", "DestinationZone", "DestinationZone2", "LibraryPosition2", "Optional", "RestRandomOrder", "ForceRevealToController", "Reveal", "NoMove");
                if p.get("DestinationZone").map(|s| s.as_str()).unwrap_or("Hand") != "Hand" || p.contains_key("NoMove") {
                    fail("Dig destination");
                    return None;
                }
                let rest_gy = match (p.get("DestinationZone2").map(|s| s.as_str()), p.get("LibraryPosition2").map(|s| s.as_str())) {
                    (None, _) | (Some("Library"), Some("-1")) | (Some("Library"), None) => false,
                    (Some("Graveyard"), _) => true,
                    _ => {
                        fail("Dig rest destination");
                        return None;
                    }
                };
                let n: u32 = p.get("DigNum")?.parse().ok()?;
                let take: u32 = match p.get("ChangeNum").map(|s| s.as_str()) {
                    None => 1,
                    Some(x) => x.parse().ok()?,
                };
                let filter = match p.get("ChangeValid") {
                    Some(v) => valid(v)?,
                    None => Selector::default(),
                };
                out.push(Effect::Dig { n, take, filter, rest_to_graveyard: rest_gy });
            }
            "Charm" => {
                fail("api Charm (in ability/trigger)");
                return None;
            }
            "Cleanup" => {}
            other => {
                fail(format!("api {other}"));
                return None;
            }
        }
        if p.get("OptionalDecider").map(|s| s == "You").unwrap_or(false) {
            out = vec![Effect::May { effects: out }];
        }
        if let Some(sub) = p.get("SubAbility") {
            let body = self.face.svars.get(sub)?.clone();
            out.extend(self.effects(&body, depth + 1)?);
        }
        Some(out)
    }
}

/// Map a Forge token script name like "c_1_1_a_thopter_flying" to a token spec.
/// Uses the bundled token table for named artifacts, otherwise decodes the name.
pub fn token_spec(script: &str) -> Option<TokenSpec> {
    let named = [("c_a_treasure_sac", "Treasure"), ("c_a_food_sac", "Food"), ("c_a_clue_draw", "Clue"), ("c_a_blood_draw", "Blood"), ("c_a_gold_sac", "Gold"), ("c_a_map_sac_explore", "Map")];
    if let Some((_, n)) = named.iter().find(|(k, _)| *k == script) {
        return crate::parser::predefined_token(n);
    }
    if let Some(t) = TOKEN_SCRIPTS.get().and_then(|m| m.get(script)) {
        return Some(t.clone());
    }
    None
}

/// Token scripts loaded from Forge's `tokenscripts` folder (set once by the loader).
pub static TOKEN_SCRIPTS: std::sync::OnceLock<BTreeMap<String, TokenSpec>> = std::sync::OnceLock::new();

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
        let Some((k, v)) = l.split_once(':') else { continue };
        match k {
            "Name" => name = v.trim_end_matches(" Token").to_string(),
            "Types" => types = v.to_string(),
            "PT" => pt = v.split_once('/').map(|(a, b)| (a.parse::<i32>().ok(), b.parse::<i32>().ok())),
            "Colors" => {
                for (w, c) in [("white", 'W'), ("blue", 'U'), ("black", 'B'), ("red", 'R'), ("green", 'G')] {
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
    let (main, subs): (Vec<&str>, Vec<&str>) = words.iter().partition(|w| ctype(w).flatten().is_some() || **w == "Legendary" || **w == "Snow");
    let type_line = format!("Token {} — {}", main.join(" "), subs.join(" "));
    let text = if other_abilities { oracle.replace("this token", "~").replace("This token", "~").replace(&name, "~") } else { String::new() };
    Some(TokenSpec { name, power: pt.and_then(|p| p.0), toughness: pt.and_then(|p| p.1), type_line: type_line.trim_end_matches(" — ").to_string(), colors, keywords, text })
}

fn cost_def(s: &str) -> Option<CostDef> {
    let mut c = CostDef::default();
    let mut mana = vec![];
    for t in s.split_whitespace() {
        if t == "T" {
            c.tap = true;
        } else if t.starts_with("Sac<1/CARDNAME") {
            c.sacrifice_self = true;
        } else if t.starts_with("Discard<1/CARDNAME") {
            c.discard_self = true;
        } else if let Some(n) = t.strip_prefix("PayLife<").and_then(|x| x.strip_suffix('>')) {
            c.pay_life = n.parse().ok()?;
        } else if let Some(x) = t.strip_prefix("AddCounter<").and_then(|x| x.strip_suffix('>')).filter(|x| x.ends_with("/LOYALTY")) {
            c.loyalty = Some(x.trim_end_matches("/LOYALTY").parse().ok()?);
        } else if let Some(x) = t.strip_prefix("SubCounter<").and_then(|x| x.strip_suffix('>')).filter(|x| x.ends_with("/LOYALTY")) {
            c.loyalty = Some(-x.trim_end_matches("/LOYALTY").parse::<i32>().ok()?);
        } else if let Some(x) = t.strip_prefix("Sac<").and_then(|x| x.strip_suffix('>')) {
            let mut it = x.split('/');
            let n: u32 = it.next()?.parse().ok()?;
            let ty = it.next()?;
            c.sacrifice_other = Some((n, Selector { controller: Some(Who::You), ..valid(ty)? }));
        } else if let Some(x) = t.strip_prefix("Discard<").and_then(|x| x.strip_suffix('>')) {
            let mut it = x.split('/');
            let n: u32 = it.next()?.parse().ok()?;
            if it.next()? != "Card" {
                fail("cost Discard (typed)");
                return None;
            }
            c.discard_cards = n;
        } else if let Some(x) = t.strip_prefix("tapXType<").and_then(|x| x.strip_suffix('>')) {
            let (n, ty) = x.split_once('/')?;
            let ty = ty.split('/').next()?;
            c.tap_others = Some((n.parse().ok()?, Selector { controller: Some(Who::You), ..valid(ty)? }));
        } else if t.chars().all(|ch| ch.is_ascii_digit()) || ["W", "U", "B", "R", "G", "C", "X", "S"].contains(&t) || t.contains('/') && !t.contains('<') {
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

fn mana_ability(p: &BTreeMap<String, String>, face: &ForgeFace) -> Option<(ManaAbilityDef, Option<String>)> {
    known_or_fail(p, &["Produced", "Amount"])?;
    let c = cost_def(p.get("Cost")?)?;
    if c.mana.is_some() || c.discard_self || c.sacrifice_other.is_some() || c.loyalty.is_some() || c.discard_cards > 0 || (c.tap_others.as_ref().map(|t| t.0 != 1).unwrap_or(false)) {
        // The mana solver can only pay tap, life, self-sacrifice and tap-another costs.
        fail("mana ability with unsupported cost");
        return None;
    }
    let mut note = None;
    let mut life = c.pay_life;
    if let Some(sub) = p.get("SubAbility") {
        let sp = params(face.svars.get(sub)?);
        let dmg: Option<u32> = sp.get("NumDmg").and_then(|s| s.parse().ok());
        if sp.get("DB").map(|s| s.as_str()) == Some("DealDamage") && sp.get("Defined").map(|s| s.as_str()) == Some("You") && dmg.is_some() && sp.get("SubAbility").is_none() {
            life += dmg.unwrap();
            note = Some(format!("{} damage to you modeled as paying {} life", dmg.unwrap(), dmg.unwrap()));
        } else {
            return None;
        }
    }
    let amount: u32 = p.get("Amount").map(|s| s.parse().ok()).unwrap_or(Some(1))?;
    let produced = p.get("Produced")?;
    let colors = ManaTypeSet::of(&ManaType::COLORS);
    let prod = if produced == "Any" {
        if amount == 1 {
            ManaProd::OneOf(colors)
        } else {
            ManaProd::AnyOneColor(amount)
        }
    } else if produced == "Combo ColorIdentity" && amount == 1 {
        ManaProd::CommanderIdentity
    } else if produced == "Combo Any" {
        if amount == 1 {
            ManaProd::OneOf(colors)
        } else {
            ManaProd::AnyCombination(amount)
        }
    } else if let Some(cs) = produced.strip_prefix("Combo ") {
        if amount != 1 {
            return None;
        }
        let v: Option<Vec<ManaType>> = cs.split_whitespace().map(ManaType::from_letter).collect();
        ManaProd::OneOf(ManaTypeSet::of(&v?))
    } else {
        let v: Option<Vec<ManaType>> = produced.split_whitespace().map(ManaType::from_letter).collect();
        let v = v?;
        let mut all = vec![];
        for _ in 0..amount {
            all.extend(v.iter().copied());
        }
        ManaProd::Fixed(all)
    };
    Some((ManaAbilityDef { tap: c.tap, life, prod, sacrifice: c.sacrifice_self, tap_others: c.tap_others }, note))
}

fn keyword_line(v: &str, fd: &mut FaceDef) -> Option<LineStatus> {
    if let Some(k) = Keyword::parse(v) {
        fd.keywords.insert(k);
        return Some(LineStatus::Implemented);
    }
    let (head, arg) = v.split_once(':').unwrap_or((v, ""));
    match head {
        "Equip" => {
            fd.activated.push(ActivatedDef::Equip { cost: mana_cost(arg)? });
        }
        "Cycling" => {
            fd.activated.push(ActivatedDef::Ability(AbilityDef {
                cost: CostDef { mana: Some(mana_cost(arg)?), discard_self: true, ..Default::default() },
                sorcery_speed: false,
                zone: AbilityZone::Hand,
                targets: vec![],
                effects: vec![Effect::Draw { who: PlayerRef::You, n: Amount::N(1) }],
                text: format!("Cycling {arg}"),
            }));
        }
        "Affinity" => {
            let per = Selector { controller: Some(Who::You), ..valid(arg)? };
            fd.cost_reductions.push(CostReduction { filter: Selector::default(), generic: 1, per: Some(per), self_only: true });
        }
        "etbCounter" => {
            let mut it = arg.split(':');
            if it.next()? != "P1P1" {
                return None;
            }
            fd.etb_plus_counters += it.next()?.parse::<i32>().ok()?;
            if it.next().is_some() {
                return None;
            }
        }
        "Enchant" => {
            let mut f = Filter::default();
            let arg = arg.trim().replace(".YouCtrl", " you control").to_lowercase();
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
            event: TriggerEvent::YouCast(Selector { not_types: vec![CardType::Creature], ..Default::default() }),
            targets: vec![],
            effects: vec![Effect::Pump { what: ObjRef::This, power: 1, toughness: 1, keywords: vec![] }],
            text: "Prowess".into(),
        }),
        "Ward" => return Some(LineStatus::Approximated("ward is not enforced".into())),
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
        "Partner" | "Partner with" | "Choose a Background" | "Friends forever" | "Doctor's companion" | "Devoid" | "Companion" => {}
        "CARDNAME can't block." => fd.keywords.insert(Keyword::CantBlock),
        "CARDNAME can't be blocked." => fd.keywords.insert(Keyword::CantBeBlocked),
        "CARDNAME attacks each combat if able." => fd.must_attack = true,
        "CARDNAME doesn't untap during your untap step." => fd.keywords.insert(Keyword::DoesntUntap),
        "CARDNAME enters tapped." | "CARDNAME enters the battlefield tapped." => fd.enters_tapped = true,
        _ => {
            fail(format!("keyword {head}"));
            return None;
        }
    }
    Some(LineStatus::Implemented)
}

/// Translate IsPresent / CheckSVar / Condition parameters into a condition.
fn condition(p: &BTreeMap<String, String>, face: &ForgeFace) -> Option<Option<Condition>> {
    let cmp = |s: Option<&String>| -> Option<(u32, Option<u32>)> {
        let s = s.map(|x| x.as_str()).unwrap_or("GE1");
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
    };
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
        return Some(Some(Condition::Present { filter: sel, min, max }));
    }
    if let Some(sv) = p.get("CheckSVar") {
        let body = face.svars.get(sv)?;
        let Some(v) = body.strip_prefix("Count$Valid ") else {
            fail(format!("condition svar {}", body.split([' ', '/']).next().unwrap_or("")));
            return None;
        };
        let (min, max) = cmp(p.get("SVarCompare"))?;
        return Some(Some(Condition::Present { filter: valid(v)?, min, max }));
    }
    if let Some(c) = p.get("Condition") {
        if c == "PlayerTurn" {
            return Some(Some(Condition::YourTurn));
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
                (_, "Battlefield", "Card.Self") => TriggerEvent::EntersSelf,
                ("Battlefield", "Graveyard", "Card.Self") => TriggerEvent::DiesSelf,
                ("Battlefield", "Graveyard", v) => TriggerEvent::Dies(valid(v)?),
                (_, "Battlefield", v) => {
                    let s = valid(v)?;
                    if s.any_type == vec![CardType::Land] && s.controller == Some(Who::You) && !s.other && s.subtypes.is_empty() {
                        TriggerEvent::LandfallYours
                    } else {
                        TriggerEvent::Enters(s)
                    }
                }
                (o, d, v) => {
                    fail(format!("trigger ChangesZone {o}->{d} {}", v.split('.').next().unwrap_or(v)));
                    return None;
                }
            }
        }
        "SpellCast" => {
            if p.get("ValidActivatingPlayer").map(|s| s.as_str()) != Some("You") {
                return None;
            }
            TriggerEvent::YouCast(valid(vc.unwrap_or("Card"))?)
        }
        "Attacks" if vc == Some("Card.Self") => TriggerEvent::AttacksSelf,
        "DamageDone" if p.get("ValidSource").map(|s| s.as_str()) == Some("Card.Self") && p.get("ValidTarget").map(|s| s.as_str()) == Some("Player") && p.get("CombatDamage").map(|s| s.as_str()) == Some("True") => TriggerEvent::CombatDamageToPlayerSelf,
        "DamageDone" if p.get("ValidTarget").map(|s| s.as_str()) == Some("Player") && p.get("CombatDamage").map(|s| s.as_str()) == Some("True") && p.get("ValidSource").map(|v| v.ends_with("YouCtrl")).unwrap_or(false) => {
            TriggerEvent::CombatDamageToPlayer(valid(p.get("ValidSource")?)?)
        }
        "Phase" if p.get("Phase").map(|s| s.as_str()) == Some("Upkeep") && p.get("ValidPlayer").map(|s| s == "Player").unwrap_or(true) => TriggerEvent::UpkeepEach,
        "Phase" if p.get("Phase").map(|s| s.as_str()) == Some("BeginCombat") && p.get("ValidPlayer").map(|s| s.as_str()) == Some("You") => TriggerEvent::BeginCombatYours,
        "Phase" if p.get("ValidPlayer").map(|s| s.as_str()) == Some("You") => match p.get("Phase")?.as_str() {
            "Upkeep" => TriggerEvent::UpkeepYours,
            "End of Turn" => TriggerEvent::EndStepYours,
            other => {
                fail(format!("trigger phase {other}"));
                return None;
            }
        },
        other => {
            fail(format!("trigger {other} {}", vc.unwrap_or("")));
            return None;
        }
    })
}

fn static_line(p: &BTreeMap<String, String>, face: &ForgeFace, fd: &mut FaceDef) -> Option<()> {
    match p.get("Mode")?.as_str() {
        m if m != "Continuous" && m != "ReduceCost" => {
            fail(format!("static {m}"));
            return None;
        }
        "Continuous" if p.get("SetMaxHandSize").map(|s| s == "Unlimited").unwrap_or(false) && p.get("Affected").map(|s| s == "You").unwrap_or(false) => {
            known_or_fail(p, &["Mode", "Affected", "SetMaxHandSize"])?;
            fd.statics.push(StaticDef::NoMaxHandSize);
        }
        "Continuous" if p.contains_key("AddAbility") => {
            known_or_fail(p, &["Mode", "Affected", "AddAbility"])?;
            let ab = face.svars.get(p.get("AddAbility")?)?;
            let ap = params(ab);
            if ap.get("AB").map(|s| s.as_str()) != Some("Mana") {
                fail("static AddAbility (non-mana)");
                return None;
            }
            let (m, _) = mana_ability(&ap, face)?;
            let filter = valid(p.get("Affected")?)?;
            fd.statics.push(StaticDef::GrantMana { filter, ability: m });
        }
        "Continuous" if p.contains_key("IsPresent") || p.contains_key("CheckSVar") || p.contains_key("Condition") => {
            let cond = condition(p, face)?.unwrap();
            let mut q = p.clone();
            for k in ["IsPresent", "PresentCompare", "CheckSVar", "SVarCompare", "Condition"] {
                q.remove(k);
            }
            let mut tmp = fd.clone();
            tmp.statics.clear();
            let kw_before = tmp.keywords;
            static_line(&q, face, &mut tmp)?;
            if tmp.keywords != kw_before || tmp.statics.len() != 1 || tmp.cda_count.is_some() {
                fail("conditional self keyword");
                return None;
            }
            let inner = tmp.statics.pop().unwrap();
            fd.statics.push(StaticDef::Conditional { condition: cond, inner: Box::new(inner) });
        }
        "Continuous" => {
            known_or_fail(p, &["Mode", "Affected", "AffectedDefined", "AddPower", "AddToughness", "AddKeyword", "CharacteristicDefining", "SetPower", "SetToughness"])?;
            let num = |k: &str| -> Option<i32> { p.get(k).map(|s| s.trim_start_matches('+').parse().ok()).unwrap_or(Some(0)) };
            if p.get("CharacteristicDefining").map(|s| s == "True").unwrap_or(false) {
                let (sp, st) = (p.get("SetPower")?, p.get("SetToughness")?);
                if sp != st {
                    return None;
                }
                let sv = face.svars.get(sp)?;
                fd.cda_count = Some(valid(sv.strip_prefix("Count$Valid ")?)?);
                return Some(());
            }
            let mut kw = KeywordSet::default();
            if let Some(k) = p.get("AddKeyword") {
                for w in k.split(" & ") {
                    kw.insert(Keyword::parse(w)?);
                }
            }
            let (pw, tg) = (num("AddPower")?, num("AddToughness")?);
            if p.contains_key("SetPower") || p.contains_key("SetToughness") {
                fail("static SetPower");
                return None;
            }
            match p.get("AffectedDefined").map(|s| s.as_str()) {
                Some("Equipped") | Some("Enchanted") => fd.statics.push(StaticDef::Attached { power: pw, toughness: tg, keywords: kw }),
                Some(x) => {
                    fail(format!("static AffectedDefined {x}"));
                    return None;
                }
                None => {
                    let Some(a) = p.get("Affected") else {
                        fail("static without Affected");
                        return None;
                    };
                    if a == "Creature.EquippedBy" || a == "Creature.EnchantedBy" || a == "Card.EquippedBy" || a == "Card.EnchantedBy" {
                        fd.statics.push(StaticDef::Attached { power: pw, toughness: tg, keywords: kw });
                    } else if a == "Card.Self" {
                        // Self-static keywords/bonuses.
                        fd.keywords = fd.keywords.union(kw);
                        if pw != 0 || tg != 0 {
                            fail("static self P/T bonus");
                            return None;
                        }
                    } else {
                        let s = valid(a)?;
                        let mut f = Filter { you_control: s.controller == Some(Who::You), other: s.other, types: s.any_type.iter().chain(s.all_types.iter()).copied().collect(), subtypes: s.subtypes.clone() };
                        if s.controller != Some(Who::You) || !s.not_types.is_empty() || s.token.is_some() || s.tapped.is_some() || s.any_type.len() > 1 {
                            fail(format!("static anthem scope {a}"));
                            return None;
                        }
                        f.types.dedup();
                        fd.statics.push(StaticDef::Anthem { filter: f, power: pw, toughness: tg, keywords: kw });
                    }
                }
            }
        }
        "ReduceCost" => {
            known_or_fail(p, &["Mode", "ValidCard", "Type", "Activator", "Amount"])?;
            if p.get("Type").map(|s| s.as_str()) != Some("Spell") || p.get("Activator").map(|s| s.as_str()) != Some("You") {
                return None;
            }
            fd.cost_reductions.push(CostReduction { filter: valid(p.get("ValidCard").map(|s| s.as_str()).unwrap_or("Card"))?, generic: p.get("Amount")?.parse().ok()?, per: None, self_only: false });
        }
        _ => return None,
    }
    Some(())
}

fn replacement_line(p: &BTreeMap<String, String>, face: &ForgeFace, fd: &mut FaceDef) -> Option<LineStatus> {
    if p.get("Event")? != "Moved" || p.get("ValidCard")? != "Card.Self" || p.get("Destination")? != "Battlefield" {
        fail(format!("replacement {}", p.get("Event").cloned().unwrap_or_default()));
        return None;
    }
    let sv = params(face.svars.get(p.get("ReplaceWith")?)?);
    if sv.get("DB")? != "Tap" || sv.get("ETB")? != "True" || sv.get("Defined")? != "Self" {
        fail(format!("replacement ETB {}", sv.get("DB").cloned().unwrap_or_default()));
        return None;
    }
    fd.enters_tapped = true;
    let conditional = sv.keys().any(|k| k.starts_with("Condition") || k == "UnlessCost") || p.keys().any(|k| k.starts_with("Condition") || k == "UnlessCost" || k == "CheckSVar");
    Some(if conditional { LineStatus::Approximated("conditional 'enters tapped': always enters tapped".into()) } else { LineStatus::Implemented })
}

fn desc(p: &BTreeMap<String, String>, raw: &str) -> String {
    p.get("SpellDescription").or(p.get("TriggerDescription")).or(p.get("Description")).cloned().unwrap_or_else(|| raw.chars().take(100).collect())
}

thread_local! {
    static FACE_INDEX: std::cell::RefCell<usize> = const { std::cell::RefCell::new(0) };
}

/// Translate one face. `base` comes from the Scryfall card (names, costs, types, P/T).
fn translate_face(ff: &ForgeFace, mut fd: FaceDef, notes: &mut Vec<String>) -> FaceDef {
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
    fd.must_attack = false;
    fd.flashback = None;
    let had_cda_note = fd.lines.iter().any(|l| l.text.starts_with("P/T ") && l.status == LineStatus::Unparsed);
    fd.cda_count = None;
    fd.lines.clear();
    let is_spell = fd.type_line.has(CardType::Instant) || fd.type_line.has(CardType::Sorcery);
    for (li, (k, v)) in ff.lines.iter().enumerate() {
        let _ = take_fail();
        let p = params(v);
        let mut tx = Tx { face: ff, targets: vec![], notes: vec![] };
        let status: Option<LineStatus> = match k.as_str() {
            "K" => keyword_line(v, &mut fd),
            "R" => replacement_line(&p, ff, &mut fd),
            "S" => static_line(&p, ff, &mut fd).map(|_| LineStatus::Implemented),
            "T" => (|| {
                known_or_fail(&p, &["Mode", "Origin", "Destination", "ValidCard", "Execute", "ValidActivatingPlayer", "ValidSource", "ValidTarget", "CombatDamage", "Phase", "ValidPlayer", "OptionalDecider", "IsPresent", "PresentCompare", "CheckSVar", "SVarCompare"])?;
                let cond = condition(&p, ff)?;
                // "Whenever CARDNAME or another creature ...": split into a self trigger and an other trigger.
                let mut events = vec![];
                match p.get("ValidCard") {
                    Some(vc) if vc.split(',').count() > 1 && vc.split(',').any(|x| x == "Card.Self") => {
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
                let mut effs = tx.effects(ff.svars.get(p.get("Execute")?)?, 0)?;
                for extra in events {
                    let mut e2 = effs.clone();
                    if p.get("OptionalDecider").map(|s| s == "You").unwrap_or(false) {
                        e2 = vec![Effect::May { effects: e2 }];
                    }
                    fd.triggers.push(TriggerDef { condition: cond.clone(), event: extra, targets: tx.targets.clone(), effects: e2, text: desc(&p, v) });
                }
                let mut st = LineStatus::Implemented;
                if p.get("OptionalDecider").map(|s| s == "You").unwrap_or(false) {
                    effs = vec![Effect::May { effects: effs }];
                }
                if effs.iter().any(|e| matches!(e, Effect::May { .. })) {
                    st = LineStatus::Approximated("optional ('you may') effects are always performed".into());
                }
                fd.triggers.push(TriggerDef { condition: cond, event: ev, targets: tx.targets.clone(), effects: effs, text: desc(&p, v) });
                Some(st)
            })(),
            "A" => (|| {
                if p.contains_key("SP") {
                    if !is_spell && p.get("SP").map(|s| s.as_str()) == Some("Attach") && fd.type_line.has_sub("Aura") {
                        // How Forge casts an Aura; our engine casts Auras from the Enchant keyword.
                        return if fd.enchant.is_some() || ff.lines.iter().any(|(k, v)| k == "K" && v.starts_with("Enchant")) { Some(LineStatus::Implemented) } else { None };
                    }
                    if !is_spell {
                        fail(format!("permanent spell ability SP {}", p.get("SP").cloned().unwrap_or_default()));
                        return None; // permanent spells' A:SP lines (auras etc.) handled elsewhere
                    }
                    if p.get("SP").map(|s| s.as_str()) == Some("Charm") {
                        known_or_fail(&p, &["Choices", "CharmNum", "MinCharmNum"])?;
                        let num: usize = p.get("CharmNum").map(|s| s.parse().ok()).unwrap_or(Some(1))?;
                        let min: usize = p.get("MinCharmNum").map(|s| s.parse().ok()).unwrap_or(Some(num))?;
                        if num > 2 {
                            fail("charm choose 3+");
                            return None;
                        }
                        let mut single = vec![];
                        for c in p.get("Choices")?.split(',') {
                            let mut t2 = Tx { face: ff, targets: vec![], notes: vec![] };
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
                                    e.append(&mut e2);
                                    modes.push((t, e));
                                }
                            }
                        }
                        fd.spell = Some(SpellDef { targets: vec![], effects: vec![], modes, choose: num as u32 });
                        return Some(LineStatus::Implemented);
                    }
                    // Parameters are validated per API inside `effects`.
                    let effs = tx.effects(v, 0)?;
                    let sp = fd.spell.get_or_insert(SpellDef { targets: vec![], effects: vec![], modes: vec![], choose: 0 });
                    let off = sp.targets.len() as u8;
                    let mut effs = effs;
                    offset_targets(&mut effs, off);
                    sp.targets.extend(tx.targets.clone());
                    sp.effects.extend(effs);
                    return Some(LineStatus::Implemented);
                }
                if p.get("AB").map(|s| s.as_str()) == Some("Mana") {
                    let (m, note) = mana_ability(&p, ff)?;
                    fd.mana_abilities.push(m);
                    return Some(note.map(LineStatus::Approximated).unwrap_or(LineStatus::Implemented));
                }
                if p.contains_key("Planeswalker") && !p.get("Cost").map(|c| c.contains("/LOYALTY>")).unwrap_or(false) {
                    fail("planeswalker ability without loyalty cost");
                    return None;
                }
                let cost = cost_def(p.get("Cost")?)?;
                let zone = match p.get("ActivationZone").map(|s| s.as_str()) {
                    None => AbilityZone::Battlefield,
                    Some("Hand") => AbilityZone::Hand,
                    Some(z) => {
                        fail(format!("activation zone {z}"));
                        return None;
                    }
                };
                let effs = tx.effects(v, 0)?;
                let approx = cost.sacrifice_other.is_some() || cost.discard_cards > 0;
                let sorcery = p.get("SorcerySpeed").map(|s| s == "True").unwrap_or(false) || cost.loyalty.is_some();
                fd.activated.push(ActivatedDef::Ability(AbilityDef { cost, sorcery_speed: sorcery, zone, targets: tx.targets.clone(), effects: effs, text: desc(&p, v) }));
                Some(if approx { LineStatus::Approximated("which permanents/cards pay the cost is chosen by a fixed rule (least valuable first)".into()) } else { LineStatus::Implemented })
            })(),
            _ => None,
        };
        notes.extend(tx.notes);
        if status.is_none() {
            let why = take_fail().unwrap_or_else(|| format!("unhandled {k}"));
            let fi = FACE_INDEX.with(|f| *f.borrow());
            LINE_REASONS.with(|r| r.borrow_mut().push((fi, li, why)));
        }
        let text = if k == "K" { v.clone() } else { desc(&p, v) };
        fd.lines.push(LineReport { text, status: status.unwrap_or(LineStatus::Unparsed) });
    }
    if had_cda_note && fd.cda_count.is_none() {
        fd.lines.push(LineReport { text: "P/T characteristic-defining ability".into(), status: LineStatus::Unparsed });
    }
    fd
}

/// Translate a Forge script for `card`. Returns None if the script does not match the card.
pub fn translate(card: &Card, script: &str) -> Option<CardDef> {
    LINE_REASONS.with(|r| r.borrow_mut().clear());
    let fc = parse_script(script);
    if fc.faces.first().map(|f| f.name != card.faces[0].name && f.name != card.name).unwrap_or(true) {
        return None;
    }
    // Characteristics and intrinsic mana from basic land types come from the parser's def.
    let base = crate::behavior::compile(card);
    let mut notes: Vec<String> = vec![];
    let mut faces = vec![];
    for (i, bf) in base.faces.iter().enumerate() {
        let intrinsic: Vec<ManaAbilityDef> = if bf.type_line.has(CardType::Land) && mtg_cards::Color::ALL.iter().any(|c| bf.type_line.has_sub(c.basic_land_type())) { bf.mana_abilities.first().cloned().into_iter().collect() } else { vec![] };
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
    let mut d = CardDef { faces, notes, script: FORGE_TRANSLATOR_VERSION.into(), ..base };
    d.tier = crate::behavior::tier_of(&d.faces, &mut d.notes, card, 0);
    Some(d)
}
