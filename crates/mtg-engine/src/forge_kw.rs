//! Forge translation of keyword, static-ability and replacement-effect mechanics (engine side:
//! `kwext`). A child module of `forge`, so it shares the translator's private helpers.
use super::*;
use crate::kwext::{KwEffect, KwStatic};

/// "etbCounter:TYPE:X" where X is an SVar computing an amount (not "X paid").
pub(super) fn etb_counter_amount(
    kind: &str,
    amt: &str,
    fd: &mut FaceDef,
    svars: &BTreeMap<String, String>,
) -> Option<()> {
    let Some(sv) = svars.get(amt) else {
        fail(format!("etbCounter amount {amt}"));
        return None;
    };
    let a = svar_amount(sv)?;
    if matches!(
        a,
        Amount::X | Amount::EventAmount | Amount::TargetPower(_) | Amount::TargetManaValue(_)
    ) || matches!(
        a,
        Amount::PreviousCount | Amount::PreviousManaValue | Amount::PreviousPower
    ) {
        fail(format!("etbCounter amount {amt}"));
        return None;
    }
    fd.kx.etb_counters.push((kind.to_string(), a));
    Some(())
}

/// Only properties that a card about to be cast can be checked for (`matches_card_face`).
fn card_face_selector_ok(s: &Selector) -> bool {
    if !s.or.is_empty() {
        let mut rest = s.clone();
        rest.or.clear();
        return rest == Selector::default() && s.or.iter().all(card_face_selector_ok);
    }
    let mut r = s.clone();
    r.any_type.clear();
    r.all_types.clear();
    r.subtypes.clear();
    r.not_types.clear();
    r.legendary = None;
    r.colors_any = 0;
    r.colors_none = 0;
    r.colorless = None;
    r.multicolor = None;
    r.keywords.clear();
    r.compare
        .retain(|c| c.0 != crate::script::StatKind::ManaValue || c.2 == crate::script::X_SENTINEL);
    r == Selector::default()
}

/// "Mode$ RaiseCost": spells cost more to cast.
pub(super) fn raise_cost(
    p: &BTreeMap<String, String>,
    face: &ForgeFace,
    fd: &mut FaceDef,
) -> Option<()> {
    known_or_fail(
        p,
        &[
            "Mode",
            "ValidCard",
            "Type",
            "Activator",
            "Amount",
            "Cost",
            "Condition",
            "EffectZone",
            "Affected",
            "ValidSpell",
        ],
    )?;
    let spell_only = match (p.get("Type"), p.get("ValidSpell")) {
        (Some(t), None) => t == "Spell",
        (None, Some(v)) => v == "Spell",
        (Some(t), Some(v)) => t == "Spell" && v == "Spell",
        _ => false,
    };
    if !spell_only {
        fail("RaiseCost for abilities");
        return None;
    }
    // The increase: Amount$ N (generic) or a mana Cost$ ("W", "1 U").
    let cost = match (p.get("Amount"), p.get("Cost")) {
        (Some(a), None) => match a.parse::<u32>() {
            Ok(n) => ManaCost::generic(n),
            Err(_) => {
                fail("RaiseCost amount");
                return None;
            }
        },
        (None, Some(c))
            if c.split_whitespace().all(|t| {
                t.chars()
                    .all(|ch| ch.is_ascii_digit() || "WUBRGC".contains(ch))
            }) =>
        {
            mana_cost(c)?
        }
        _ => {
            fail("RaiseCost non-mana cost");
            return None;
        }
    };
    let vc = p.get("ValidCard").or(p.get("Affected")).map(|s| s.as_str());
    let self_card = matches!(vc, Some("Card.Self"));
    if self_card {
        // "This spell costs {N} more [as long as it's (not) your turn]".
        if p.get("EffectZone").map(|z| z != "All").unwrap_or(true) || p.contains_key("Cost") {
            fail("self RaiseCost variant");
            return None;
        }
        let cond = match p.get("Condition").map(|s| s.as_str()) {
            None => None,
            Some("PlayerTurn") => Some(Condition::YourTurn),
            Some("NotPlayerTurn") => Some(Condition::NotYourTurn),
            Some(c) => {
                fail(format!("RaiseCost condition {c}"));
                return None;
            }
        };
        if p.contains_key("Activator") && p.get("Activator").map(|a| a != "You").unwrap_or(false) {
            fail("self RaiseCost activator");
            return None;
        }
        fd.kx.self_tax.push((cost.mana_value(), cond));
        return Some(());
    }
    if p.contains_key("EffectZone") || p.contains_key("Affected") {
        fail("RaiseCost zone");
        return None;
    }
    let filter = match vc {
        None => Selector::default(),
        Some(v) => valid(v)?,
    };
    if !card_face_selector_ok(&filter) {
        fail("RaiseCost card filter");
        return None;
    }
    let caster = match p.get("Activator").map(|s| s.as_str()) {
        None | Some("Player") => Who::Any,
        Some("You") => Who::You,
        Some("Opponent") | Some("Player.Opponent") => Who::Opponents,
        Some(a) => {
            fail(format!("RaiseCost activator {a}"));
            return None;
        }
    };
    let your_turn = match p.get("Condition").map(|s| s.as_str()) {
        None => false,
        Some("PlayerTurn") => true,
        Some(c) => {
            fail(format!("RaiseCost condition {c}"));
            return None;
        }
    };
    let _ = face;
    fd.statics.push(StaticDef::Kw(KwStatic::RaiseCost {
        filter,
        caster,
        cost,
        your_turn,
    }));
    Some(())
}

impl<'a> Tx<'a> {
    /// "ReplaceDyingDefined$ ...": if the affected creature would die this turn, exile it instead.
    pub(super) fn kw_replace_dying(
        &mut self,
        d: &str,
        api: &str,
        p: &BTreeMap<String, String>,
        first_target: usize,
        out: &mut Vec<Effect>,
    ) -> Option<()> {
        let (base, creature_only) = match d.strip_suffix(".Creature") {
            Some(b) => (b, true),
            None => (d, false),
        };
        let new_target = (self.targets.len() > first_target).then_some(first_target as u8);
        let what = match (base, api) {
            ("Targeted" | "ThisTargetedCard", "DealDamage" | "Pump") => ObjRef::Target(new_target?),
            ("Remembered", "DealDamage") if p.contains_key("RememberDamaged") => {
                ObjRef::Target(new_target?)
            }
            ("Remembered", "DamageAll") if p.contains_key("RememberDamaged") => {
                ObjRef::Each(valid(p.get("ValidCards")?)?)
            }
            _ => {
                fail(format!("ReplaceDyingDefined {d} ({api})"));
                return None;
            }
        };
        let damaged_only = base == "Remembered";
        if !matches!(api, "DealDamage" | "DamageAll" | "Pump")
            || p.contains_key("DamageSource")
            || p.contains_key("DividedAsYouChoose")
        {
            fail(format!("ReplaceDyingDefined {d} ({api})"));
            return None;
        }
        out.push(Effect::Kw(KwEffect::ExileIfDies {
            what,
            damaged_only,
            creature_only,
        }));
        Some(())
    }
}

/// "K:Morph:cost", "K:Megamorph:cost", "K:Disguise:cost" (mana costs only).
pub(super) fn morph(head: &str, arg: &str, fd: &mut FaceDef) -> Option<LineStatus> {
    if arg.contains('<') || arg.contains('$') {
        fail(format!("{head} with a non-mana cost"));
        return None;
    }
    let cost = mana_cost(arg)?;
    fd.kx.morph = Some(crate::kwext::Morph {
        cost,
        mega: head == "Megamorph",
    });
    fd.alt_costs.push(AltCost {
        cost: ManaCost::generic(3),
        label: crate::kwext::FACE_DOWN_ALT.into(),
        ..Default::default()
    });
    Some(if head == "Disguise" {
        LineStatus::Approximated(
            "disguise: the face-down creature's ward {2} is not enforced".into(),
        )
    } else {
        LineStatus::Implemented
    })
}

/// "Mode$ TurnFaceUp" triggers.
pub(super) fn turned_face_up(vc: &str) -> Option<TriggerEvent> {
    let sel = match vc {
        "Card.Self" | "Creature.Self" | "Permanent.Self" => Selector {
            self_only: true,
            ..Default::default()
        },
        v => valid(v)?,
    };
    Some(TriggerEvent::Kw(crate::kwext::KwTrigger::TurnedFaceUp(sel)))
}

/// "Transformed$ True" on a ChangeZone to the battlefield: the card enters transformed.
pub(super) fn enter_transformed(t: &str, out: &mut Vec<Effect>) -> Option<()> {
    match (t, out.as_slice()) {
        ("True", [Effect::ReturnToBattlefield { what, .. }]) => {
            let what = what.clone();
            out.insert(0, Effect::Kw(KwEffect::EnterTransformed { what }));
            Some(())
        }
        _ => {
            fail("param Transformed");
            None
        }
    }
}

/// "K:Protection:<Valid>:<desc>", "Protection from each color", "Protection from everything".
/// Protection stops damage, blocking, targeting and Auras/Equipment attaching by targeting.
pub(super) fn protection(head: &str, arg: &str, fd: &mut FaceDef) -> Option<LineStatus> {
    match head {
        "Protection from each color" => {
            for c in mtg_cards::Color::ALL {
                fd.keywords.insert(Keyword::protection_from(c));
            }
        }
        "Protection from everything" => fd.kx.protections.push(Selector::default()),
        _ => {
            let v = arg.split(':').next().unwrap_or("");
            let sel = valid(v)?;
            fd.kx.protections.push(sel);
        }
    }
    Some(LineStatus::Implemented)
}
