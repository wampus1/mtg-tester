//! Rule-based oracle-text parser (compiler v1). Maps common oracle templates to DSL scripts.
//! Input lines are pre-processed: reminder text removed, the card's own name replaced by `~`.
//! Matching is done on lowercase text. Anything not matched is reported as inert.
use crate::behavior::{Keyword, KeywordSet, ManaAbilityDef, ManaProd};
use crate::mana::{ManaType, ManaTypeSet};
use crate::script::*;
use crate::state::CounterKind;
use mtg_cards::{CardType, ManaCost};
use once_cell::sync::Lazy;
use regex::Regex;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: Lazy<Regex> = Lazy::new(|| Regex::new($pat).unwrap());
    };
}

pub fn number(w: &str) -> Option<i32> {
    Some(match w {
        "a" | "an" | "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        _ => return w.parse().ok(),
    })
}

fn amount(w: &str) -> Option<Amount> {
    if w == "x" {
        Some(Amount::X)
    } else {
        number(w).map(Amount::N)
    }
}

fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// Parse a noun phrase like "creature", "nonland permanent", "artifact or enchantment",
/// "creature an opponent controls", "creature you control", "goblin" into a selector.
pub fn selector(phrase: &str) -> Option<Selector> {
    let mut s = Selector::default();
    let mut p = phrase.trim().to_string();
    for (suffix, who) in [
        (" an opponent controls", Who::Opponents),
        (" your opponents control", Who::Opponents),
        (" you control", Who::You),
        (" you don't control", Who::Opponents),
    ] {
        if let Some(x) = p.strip_suffix(suffix) {
            s.controller = Some(who);
            p = x.to_string();
        }
    }
    if let Some(x) = p.strip_prefix("another ") {
        s.other = true;
        p = x.to_string();
    }
    if let Some(x) = p.strip_prefix("other ") {
        s.other = true;
        p = x.to_string();
    }
    let words: Vec<&str> = p.split_whitespace().collect();
    let mut i = 0;
    let mut saw_type = false;
    while i < words.len() {
        let w = words[i].trim_end_matches('s');
        let w_full = words[i];
        match w_full {
            "or" | "and" | "and/or" => {
                i += 1;
                continue;
            }
            "basic" => {
                s.basic = true;
                i += 1;
                continue;
            }
            "token" | "tokens" => {
                s.token = Some(true);
                i += 1;
                continue;
            }
            "nontoken" => {
                s.token = Some(false);
                i += 1;
                continue;
            }
            "tapped" => {
                s.tapped = Some(true);
                i += 1;
                continue;
            }
            "untapped" => {
                s.tapped = Some(false);
                i += 1;
                continue;
            }
            "card" | "cards" | "spell" | "spells" => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let t = match w {
            "creature" => Some(CardType::Creature),
            "artifact" => Some(CardType::Artifact),
            "enchantment" => Some(CardType::Enchantment),
            "land" => Some(CardType::Land),
            "planeswalker" => Some(CardType::Planeswalker),
            "instant" => Some(CardType::Instant),
            "sorcery" | "sorcerie" => Some(CardType::Sorcery),
            "battle" => Some(CardType::Battle),
            "permanent" => None,
            _ => {
                if let Some(nt) = w_full.strip_prefix("non") {
                    let nt = nt.trim_end_matches('s');
                    let t = match nt {
                        "creature" => CardType::Creature,
                        "land" => CardType::Land,
                        "artifact" => CardType::Artifact,
                        "enchantment" => CardType::Enchantment,
                        _ => return None,
                    };
                    s.not_types.push(t);
                    i += 1;
                    continue;
                }
                // Subtype (e.g. goblin, forest, equipment): only single letters words.
                // Color and status words are properties, not subtypes; not representable yet.
                if [
                    "colorles",
                    "colorless",
                    "multicolored",
                    "monocolored",
                    "white",
                    "blue",
                    "black",
                    "red",
                    "green",
                    "commander",
                    "legendary",
                    "historic",
                    "attacking",
                    "blocking",
                    "modified",
                    "outlaw",
                    "face-down",
                    "snow",
                ]
                .contains(&w)
                    || ["colorless", "multicolored"].contains(&w_full)
                {
                    return None;
                }
                if w.chars().all(|c| c.is_ascii_alphabetic())
                    && w.len() > 2
                    && ![
                        "with", "that", "the", "this", "from", "your", "each", "any", "target",
                        "power", "mana", "value", "less", "greater",
                    ]
                    .contains(&w)
                {
                    let sub = match w {
                        "forest" | "island" | "swamp" | "mountain" | "plain" => {
                            if w == "plain" {
                                "Plains".to_string()
                            } else {
                                cap(w)
                            }
                        }
                        "elve" => "Elf".to_string(),
                        "dwarve" => "Dwarf".to_string(),
                        _ => cap(w),
                    };
                    s.subtypes.push(sub);
                    saw_type = true;
                    i += 1;
                    continue;
                }
                return None;
            }
        };
        if let Some(t) = t {
            s.any_type.push(t);
        }
        saw_type = true;
        i += 1;
    }
    let _ = saw_type;
    Some(s)
}

fn obj_target(kind_phrase: &str) -> Option<TargetSpec> {
    let f = selector(kind_phrase)?;
    Some(TargetSpec {
        kind: TargetKind::Permanent,
        filter: f,
        optional: false,
    })
}

struct Ctx {
    targets: Vec<TargetSpec>,
}

impl Ctx {
    fn add_target(&mut self, t: TargetSpec) -> u8 {
        self.targets.push(t);
        (self.targets.len() - 1) as u8
    }
}

fn token_spec(desc: &str) -> Option<TokenSpec> {
    // "1/1 colorless thopter artifact creature" [with flying]
    re!(
        TOK,
        r"^(\d+)/(\d+) ((?:(?:white|blue|black|red|green|colorless)(?:,| and| ) ?)+)([a-z ]+?) ?((?:artifact |enchantment |land )*)creature$"
    );
    let (body, kws) = match desc.split_once(" with ") {
        Some((b, k)) => (b, Some(k)),
        None => (desc, None),
    };
    let c = TOK.captures(body.trim())?;
    let colors_s = &c[3];
    let mut colors = String::new();
    for (w, l) in [
        ("white", 'W'),
        ("blue", 'U'),
        ("black", 'B'),
        ("red", 'R'),
        ("green", 'G'),
    ] {
        if colors_s.contains(w) {
            colors.push(l);
        }
    }
    let subtypes: Vec<String> = c[4].split_whitespace().map(cap).collect();
    let mut keywords = vec![];
    let mut text = String::new();
    if let Some(k) = kws.filter(|k| k.trim().starts_with('"')) {
        // Quoted ability: becomes the token's rules text.
        text = k
            .trim()
            .trim_matches('"')
            .replace("this token", "~")
            .replace("this creature", "~");
    } else if let Some(k) = kws {
        let k = k.trim();
        for part in k.replace(" and ", ", ").split(',') {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            keywords.push(Keyword::parse(p)?);
        }
    }
    let extra: Vec<String> = c[5].split_whitespace().map(cap).collect();
    let mut tl = String::from("Token ");
    for e in &extra {
        tl.push_str(e);
        tl.push(' ');
    }
    tl.push_str("Creature — ");
    tl.push_str(&subtypes.join(" "));
    Some(TokenSpec {
        name: subtypes.join(" "),
        power: c[1].parse().ok(),
        toughness: c[2].parse().ok(),
        type_line: tl,
        colors,
        keywords,
        text,
    })
}

static PREDEFINED: Lazy<Vec<TokenSpec>> = Lazy::new(|| {
    #[derive(serde::Deserialize)]
    struct T {
        name: String,
        type_line: String,
        text: String,
    }
    let v: Vec<T> = serde_json::from_str(include_str!("../../../data/tokens.json"))
        .expect("data/tokens.json parses");
    v.into_iter()
        .map(|t| TokenSpec {
            name: t.name,
            power: None,
            toughness: None,
            type_line: t.type_line,
            colors: String::new(),
            keywords: vec![],
            text: t.text,
        })
        .collect()
});

pub fn predefined_token(name: &str) -> Option<TokenSpec> {
    PREDEFINED
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(name))
        .cloned()
}

/// Parse one effect sentence (no trailing period).
fn effect(s: &str, cx: &mut Ctx) -> Option<Vec<Effect>> {
    let s = s.trim().trim_end_matches('.');
    re!(
        DRAW,
        r"^(?:you )?draws? (a|an|one|two|three|four|five|six|seven|x|\d+) cards?$"
    );
    re!(
        TP_DRAW,
        r"^target player draws (a|one|two|three|four|five|x|\d+) cards?$"
    );
    re!(
        EACH_DRAW,
        r"^each player draws (a|one|two|three|x|\d+) cards?$"
    );
    re!(
        GAIN,
        r"^you gain (a|one|two|three|four|five|six|seven|eight|ten|x|\d+) life$"
    );
    re!(
        LOSE_YOU,
        r"^you lose (a|one|two|three|four|five|x|\d+) life$"
    );
    re!(
        EACH_OPP_LOSE,
        r"^each opponent loses (a|one|two|three|four|five|x|\d+) life$"
    );
    re!(
        DRAIN,
        r"^each opponent loses (a|one|two|three|four|five|x|\d+) life and you gain (a|one|two|three|four|five|x|\d+) life$"
    );
    re!(
        TP_LOSE,
        r"^target (player|opponent) loses (a|one|two|three|four|five|x|\d+) life$"
    );
    re!(
        DMG,
        r"^~ deals (a|one|two|three|four|five|six|seven|x|\d+) damage to (any target|target creature or planeswalker|target creature or player|target player or planeswalker|target creature|target player|target opponent|target planeswalker|each opponent|each player|each creature|each other creature|each creature your opponents control|each creature you don't control|each creature and each player|target opponent or planeswalker)$"
    );
    re!(DESTROY_T, r"^destroy (up to one )?target (.+)$");
    re!(EXILE_T, r"^exile (up to one )?target (.+)$");
    re!(
        BOUNCE_T,
        r"^return (up to one )?target (.+?) to (its owner's|their owner's) hand$"
    );
    re!(DESTROY_ALL, r"^destroy all (.+)$");
    re!(EXILE_ALL, r"^exile all (.+)$");
    re!(COUNTER, r"^counter target (.*?)spell$");
    re!(
        CREATE,
        r"^create (a|an|one|two|three|four|five|x|\d+) (tapped )?(.+?) tokens?( with .+)?$"
    );
    re!(
        SEARCH,
        r"^search your library for (a|an|up to one|up to two|two) (.+?) cards?, (?:reveal (?:it|that card|them|those cards), )?put (?:it|that card|them|those cards) (into your hand|onto the battlefield tapped|onto the battlefield|on top of your library)(?:,)? then shuffle$"
    );
    re!(
        SEARCH2,
        r"^search your library for up to two basic land cards, reveal those cards, put one onto the battlefield tapped and the other into your hand, then shuffle$"
    );
    re!(SCRY, r"^scry (\d+)$");
    re!(SURVEIL, r"^surveil (\d+)$");
    re!(MILL, r"^mill (a|one|two|three|four|five|x|\d+) cards?$");
    re!(
        TP_MILL,
        r"^target player mills (a|one|two|three|four|five|x|\d+) cards?$"
    );
    re!(
        COUNTERS,
        r"^put (a|an|one|two|three|four|five|x|\d+) \+1/\+1 counters? on (target creature you control|target creature|~|each creature you control|each other creature you control)$"
    );
    re!(
        PUMP,
        r"^(target creature|~|creatures you control|other creatures you control|target creature you control) gets? ([+-]\d+)/([+-]\d+)(?: and gains? (.+?))? until end of turn$"
    );
    re!(ADD, r"^add ((?:\{[wubrgc]\})+)$");
    re!(ADD_ANY, r"^add (one|two|three) mana of any (?:one )?color$");
    re!(EXTRA_LAND, r"^you may play an additional land this turn$");
    re!(
        RETURN_GY,
        r"^return (up to one )?target (.+?) card from your graveyard to (your hand|the battlefield)$"
    );
    re!(TAP_T, r"^tap target (.+)$");
    re!(UNTAP_T, r"^untap target (.+)$");
    re!(UNTAP_ALL, r"^untap all (.+)$");
    re!(
        TP_DISCARD,
        r"^target (player|opponent) discards (a|one|two|three|x|\d+) cards?$"
    );
    re!(
        EACH_OPP_DISCARD,
        r"^each opponent discards (a|one|two|\d+) cards?$"
    );
    re!(YOU_DISCARD, r"^discard (a|one|two|three|\d+) cards?$");
    re!(
        SAC,
        r"^(each player|each opponent|target player|target opponent) sacrifices (a|an|one|two|\d+) (.+?)$"
    );
    re!(
        LAND_FROM_HAND,
        r"^(?:you may )?put a land card from your hand onto the battlefield( tapped)?$"
    );
    re!(
        BRAINSTORM,
        r"^draw (\w+) cards, then put (\w+) cards from your hand on top of your library in any order$"
    );
    re!(LOOT, r"^draw (\w+) cards?, then discard (\w+) cards?$");
    if let Some(rest) = s.strip_prefix("you may ") {
        if !rest.starts_with("put a land card") && !rest.starts_with("play an additional") {
            let inner = effect(rest, cx)?;
            return Some(vec![Effect::May { effects: inner }]);
        }
    }
    if let Some(c) = BRAINSTORM.captures(s) {
        return Some(vec![
            Effect::Draw {
                who: PlayerRef::You,
                n: amount(&c[1])?,
            },
            Effect::PutFromHandOnTop {
                n: number(&c[2])? as u32,
            },
        ]);
    }
    if let Some(c) = LOOT.captures(s) {
        return Some(vec![
            Effect::Draw {
                who: PlayerRef::You,
                n: amount(&c[1])?,
            },
            Effect::Discard {
                who: PlayerRef::You,
                n: amount(&c[2])?,
            },
        ]);
    }
    if !s.starts_with("search your library") {
        if let Some((a, b)) = s.split_once(", then ") {
            let mut v = effect(a, cx)?;
            v.extend(effect(b, cx)?);
            return Some(v);
        }
    }
    if let Some(c) = DRAW.captures(s) {
        return Some(vec![Effect::Draw {
            who: PlayerRef::You,
            n: amount(&c[1])?,
        }]);
    }
    if let Some(c) = TP_DRAW.captures(s) {
        let t = cx.add_target(TargetSpec {
            kind: TargetKind::Player,
            filter: Selector::default(),
            optional: false,
        });
        return Some(vec![Effect::Draw {
            who: PlayerRef::Target(t),
            n: amount(&c[1])?,
        }]);
    }
    if let Some(c) = EACH_DRAW.captures(s) {
        return Some(vec![Effect::Draw {
            who: PlayerRef::EachPlayer,
            n: amount(&c[1])?,
        }]);
    }
    if let Some(c) = DRAIN.captures(s) {
        return Some(vec![
            Effect::LoseLife {
                who: PlayerRef::EachOpponent,
                n: amount(&c[1])?,
            },
            Effect::GainLife {
                who: PlayerRef::You,
                n: amount(&c[2])?,
            },
        ]);
    }
    if let Some(c) = GAIN.captures(s) {
        return Some(vec![Effect::GainLife {
            who: PlayerRef::You,
            n: amount(&c[1])?,
        }]);
    }
    if let Some(c) = LOSE_YOU.captures(s) {
        return Some(vec![Effect::LoseLife {
            who: PlayerRef::You,
            n: amount(&c[1])?,
        }]);
    }
    if let Some(c) = EACH_OPP_LOSE.captures(s) {
        return Some(vec![Effect::LoseLife {
            who: PlayerRef::EachOpponent,
            n: amount(&c[1])?,
        }]);
    }
    if let Some(c) = TP_LOSE.captures(s) {
        let kind = if &c[1] == "opponent" {
            TargetKind::Opponent
        } else {
            TargetKind::Player
        };
        let t = cx.add_target(TargetSpec {
            kind,
            filter: Selector::default(),
            optional: false,
        });
        return Some(vec![Effect::LoseLife {
            who: PlayerRef::Target(t),
            n: amount(&c[2])?,
        }]);
    }
    if let Some(c) = DMG.captures(s) {
        let n = amount(&c[1])?;
        let what = &c[2];
        let creature = Selector {
            any_type: vec![CardType::Creature],
            ..Default::default()
        };
        return Some(vec![match what {
            "each opponent" => Effect::DamagePlayers {
                who: PlayerRef::EachOpponent,
                n,
            },
            "each player" => Effect::DamagePlayers {
                who: PlayerRef::EachPlayer,
                n,
            },
            "each creature" => Effect::DamageEach {
                filter: creature,
                n,
            },
            "each other creature" => Effect::DamageEach {
                filter: Selector {
                    other: true,
                    ..creature
                },
                n,
            },
            "each creature your opponents control" | "each creature you don't control" => {
                Effect::DamageEach {
                    filter: Selector {
                        controller: Some(Who::Opponents),
                        ..creature
                    },
                    n,
                }
            }
            "each creature and each player" => {
                return Some(vec![
                    Effect::DamageEach {
                        filter: creature,
                        n: n.clone(),
                    },
                    Effect::DamagePlayers {
                        who: PlayerRef::EachPlayer,
                        n,
                    },
                ]);
            }
            _ => {
                let spec = match what {
                    "any target" | "target creature or player" => TargetSpec {
                        kind: TargetKind::AnyTarget,
                        filter: Selector::default(),
                        optional: false,
                    },
                    "target player" => TargetSpec {
                        kind: TargetKind::Player,
                        filter: Selector::default(),
                        optional: false,
                    },
                    "target opponent" => TargetSpec {
                        kind: TargetKind::Opponent,
                        filter: Selector::default(),
                        optional: false,
                    },
                    "target creature" => obj_target("creature")?,
                    "target planeswalker" => obj_target("planeswalker")?,
                    "target creature or planeswalker" => obj_target("creature or planeswalker")?,
                    _ => TargetSpec {
                        kind: TargetKind::AnyTarget,
                        filter: Selector {
                            not_types: vec![CardType::Creature],
                            ..Default::default()
                        },
                        optional: false,
                    },
                };
                let t = cx.add_target(spec);
                Effect::DamageTarget { target: t, n }
            }
        }]);
    }
    if let Some(c) = COUNTER.captures(s) {
        let f = if c[1].trim().is_empty() {
            Selector::default()
        } else {
            selector(c[1].trim())?
        };
        let t = cx.add_target(TargetSpec {
            kind: TargetKind::Spell,
            filter: f,
            optional: false,
        });
        return Some(vec![Effect::CounterSpell {
            target: t,
            unless: None,
            exile: false,
        }]);
    }
    if let Some(c) = RETURN_GY.captures(s) {
        let f = selector(&c[2])?;
        let t = cx.add_target(TargetSpec {
            kind: TargetKind::GraveyardCard,
            filter: Selector {
                controller: Some(Who::You),
                ..f
            },
            optional: c.get(1).is_some(),
        });
        let to = if &c[3] == "your hand" {
            SearchDest::Hand
        } else {
            SearchDest::Battlefield { tapped: false }
        };
        return Some(vec![Effect::ReturnFromGraveyard { target: t, to }]);
    }
    for (re, mk) in [(&*DESTROY_T, 0), (&*EXILE_T, 1), (&*BOUNCE_T, 2)] {
        if let Some(c) = re.captures(s) {
            let mut spec = obj_target(&c[2])?;
            spec.optional = c.get(1).is_some();
            let t = cx.add_target(spec);
            let what = ObjRef::Target(t);
            return Some(vec![match mk {
                0 => Effect::Destroy { what },
                1 => Effect::Exile { what },
                _ => Effect::Bounce { what },
            }]);
        }
    }
    if let Some(c) = DESTROY_ALL.captures(s) {
        return Some(vec![Effect::Destroy {
            what: ObjRef::Each(selector(&c[1])?),
        }]);
    }
    if let Some(c) = EXILE_ALL.captures(s) {
        if c[1].contains("graveyard") {
            return None;
        }
        return Some(vec![Effect::Exile {
            what: ObjRef::Each(selector(&c[1])?),
        }]);
    }
    if let Some(c) = CREATE.captures(s) {
        let n = amount(&c[1])?;
        let tapped = c.get(2).is_some();
        let desc = format!("{}{}", &c[3], c.get(4).map(|m| m.as_str()).unwrap_or(""));
        let spec = predefined_token(&c[3]).or_else(|| token_spec(&desc))?;
        return Some(vec![Effect::CreateToken {
            token: spec,
            n,
            tapped,
            pt: None,
        }]);
    }
    if SEARCH2.is_match(s) {
        let basic = Selector {
            any_type: vec![CardType::Land],
            basic: true,
            ..Default::default()
        };
        return Some(vec![
            Effect::Search {
                filter: basic.clone(),
                n: 1,
                to: SearchDest::Battlefield { tapped: true },
                who: PlayerRef::You,
            },
            Effect::Search {
                filter: basic,
                n: 1,
                to: SearchDest::Hand,
                who: PlayerRef::You,
            },
        ]);
    }
    if let Some(c) = SEARCH.captures(s) {
        let n = match &c[1] {
            "up to two" | "two" => 2,
            _ => 1,
        };
        let what = c[2].trim();
        let f = if what.is_empty() {
            Selector::default()
        } else {
            selector(what)?
        };
        let to = match &c[3] {
            "into your hand" => SearchDest::Hand,
            "onto the battlefield tapped" => SearchDest::Battlefield { tapped: true },
            "onto the battlefield" => SearchDest::Battlefield { tapped: false },
            _ => SearchDest::LibraryTop,
        };
        return Some(vec![Effect::Search {
            filter: f,
            n,
            to,
            who: PlayerRef::You,
        }]);
    }
    if let Some(c) = SCRY.captures(s) {
        return Some(vec![Effect::Scry {
            n: c[1].parse().ok()?,
        }]);
    }
    if let Some(c) = SURVEIL.captures(s) {
        return Some(vec![Effect::Surveil {
            n: c[1].parse().ok()?,
        }]);
    }
    if let Some(c) = MILL.captures(s) {
        return Some(vec![Effect::Mill {
            who: PlayerRef::You,
            n: amount(&c[1])?,
        }]);
    }
    if let Some(c) = TP_MILL.captures(s) {
        let t = cx.add_target(TargetSpec {
            kind: TargetKind::Player,
            filter: Selector::default(),
            optional: false,
        });
        return Some(vec![Effect::Mill {
            who: PlayerRef::Target(t),
            n: amount(&c[1])?,
        }]);
    }
    if let Some(c) = COUNTERS.captures(s) {
        let n = amount(&c[1])?;
        let what = match &c[2] {
            "~" => ObjRef::This,
            "each creature you control" => ObjRef::Each(Selector {
                any_type: vec![CardType::Creature],
                controller: Some(Who::You),
                ..Default::default()
            }),
            "each other creature you control" => ObjRef::Each(Selector {
                any_type: vec![CardType::Creature],
                controller: Some(Who::You),
                other: true,
                ..Default::default()
            }),
            other => {
                ObjRef::Target(cx.add_target(obj_target(other.trim_start_matches("target "))?))
            }
        };
        return Some(vec![Effect::AddCounters {
            what,
            kind: CounterKind::PlusOne,
            n,
        }]);
    }
    if let Some(c) = PUMP.captures(s) {
        let what = match &c[1] {
            "~" => ObjRef::This,
            "creatures you control" => ObjRef::Each(Selector {
                any_type: vec![CardType::Creature],
                controller: Some(Who::You),
                ..Default::default()
            }),
            "other creatures you control" => ObjRef::Each(Selector {
                any_type: vec![CardType::Creature],
                controller: Some(Who::You),
                other: true,
                ..Default::default()
            }),
            other => {
                ObjRef::Target(cx.add_target(obj_target(other.trim_start_matches("target "))?))
            }
        };
        let mut kws = vec![];
        if let Some(k) = c.get(4) {
            for part in k.as_str().replace(" and ", ", ").split(',') {
                let p = part.trim();
                if !p.is_empty() {
                    kws.push(Keyword::parse(p)?);
                }
            }
        }
        return Some(vec![Effect::Pump {
            what,
            power: c[2].parse().ok()?,
            toughness: c[3].parse().ok()?,
            keywords: kws,
        }]);
    }
    if let Some(c) = ADD.captures(s) {
        let v: Vec<ManaType> = c[1]
            .trim_matches(|x| x == '{' || x == '}')
            .split("}{")
            .filter_map(|l| ManaType::from_letter(&l.to_ascii_uppercase()))
            .collect();
        return Some(vec![Effect::AddMana {
            produce: v,
            any_color: 0,
        }]);
    }
    if let Some(c) = ADD_ANY.captures(s) {
        return Some(vec![Effect::AddMana {
            produce: vec![],
            any_color: number(&c[1])? as u32,
        }]);
    }
    if EXTRA_LAND.is_match(s) {
        return Some(vec![Effect::ExtraLandPlays { n: 1 }]);
    }
    if let Some(c) = LAND_FROM_HAND.captures(s) {
        return Some(vec![Effect::PutLandFromHand {
            tapped: c.get(1).is_some(),
        }]);
    }
    if let Some(c) = TAP_T.captures(s) {
        let t = cx.add_target(obj_target(&c[1])?);
        return Some(vec![Effect::Tap {
            what: ObjRef::Target(t),
        }]);
    }
    if let Some(c) = UNTAP_T.captures(s) {
        let t = cx.add_target(obj_target(&c[1])?);
        return Some(vec![Effect::Untap {
            what: ObjRef::Target(t),
        }]);
    }
    if let Some(c) = UNTAP_ALL.captures(s) {
        return Some(vec![Effect::Untap {
            what: ObjRef::Each(selector(&c[1])?),
        }]);
    }
    if let Some(c) = TP_DISCARD.captures(s) {
        let kind = if &c[1] == "opponent" {
            TargetKind::Opponent
        } else {
            TargetKind::Player
        };
        let t = cx.add_target(TargetSpec {
            kind,
            filter: Selector::default(),
            optional: false,
        });
        return Some(vec![Effect::Discard {
            who: PlayerRef::Target(t),
            n: amount(&c[2])?,
        }]);
    }
    if let Some(c) = EACH_OPP_DISCARD.captures(s) {
        return Some(vec![Effect::Discard {
            who: PlayerRef::EachOpponent,
            n: amount(&c[1])?,
        }]);
    }
    if let Some(c) = YOU_DISCARD.captures(s) {
        return Some(vec![Effect::Discard {
            who: PlayerRef::You,
            n: amount(&c[1])?,
        }]);
    }
    if let Some(c) = SAC.captures(s) {
        let who = match &c[1] {
            "each player" => PlayerRef::EachPlayer,
            "each opponent" => PlayerRef::EachOpponent,
            w => {
                let kind = if w.ends_with("opponent") {
                    TargetKind::Opponent
                } else {
                    TargetKind::Player
                };
                PlayerRef::Target(cx.add_target(TargetSpec {
                    kind,
                    filter: Selector::default(),
                    optional: false,
                }))
            }
        };
        return Some(vec![Effect::Sacrifice {
            who,
            filter: selector(&c[3])?,
            n: amount(&c[2])?,
        }]);
    }
    None
}

/// Parse a sequence of sentences into effects.
pub fn effects(text: &str, targets: &mut Vec<TargetSpec>) -> Option<Vec<Effect>> {
    let mut cx = Ctx {
        targets: std::mem::take(targets),
    };
    let mut out = vec![];
    let t = text.trim().trim_end_matches('.');
    for sentence in t.split(". ") {
        let s = sentence.trim();
        if s.is_empty() {
            continue;
        }
        out.extend(effect(s, &mut cx)?);
    }
    *targets = cx.targets;
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Result of parsing a line.
pub enum Parsed {
    Keywords(KeywordSet),
    Mana(ManaAbilityDef, Option<String>),
    EntersTapped(Option<String>),
    Static(crate::behavior::StaticDef),
    Equip(ManaCost),
    Enchant(crate::behavior::Filter),
    DeckBuilding,
    Approx(String),
    Spell(SpellDef),
    Trigger(TriggerDef),
    Ability(AbilityDef),
    CostReduction(CostReduction),
    Cda(Selector),
    SelfPumpPer(Selector),
    EtbCounters(i32),
    MustAttack,
    Flashback(ManaCost),
    NoOp,
}

fn parse_costs(s: &str) -> Option<CostDef> {
    let mut c = CostDef::default();
    for part in s.split(", ") {
        let p = part.trim();
        if p == "{t}" {
            c.tap = true;
        } else if p.starts_with('{') {
            let m = ManaCost::parse(&p.to_ascii_uppercase()).ok()?;
            c.mana = Some(match c.mana.take() {
                None => m,
                Some(prev) => {
                    let mut v = prev.symbols.clone();
                    v.extend(m.symbols);
                    ManaCost {
                        symbols: v,
                        exists: true,
                    }
                }
            });
        } else if p == "sacrifice ~" {
            c.sacrifice_self = true;
        } else if p == "discard ~" {
            c.discard_self = true;
        } else if let Some(n) = p.strip_prefix("pay ").and_then(|x| x.strip_suffix(" life")) {
            c.pay_life = number(n)? as u32;
        } else if let Some(rest) = p.strip_prefix("tap ") {
            re!(TAPN, r"^(an|one|two|three|\d+) untapped (.+?) you control$");
            let cc = TAPN.captures(rest)?;
            c.tap_others = Some((
                number(&cc[1])? as u32,
                Selector {
                    controller: Some(Who::You),
                    ..selector(&cc[2])?
                },
            ));
        } else {
            return None;
        }
    }
    Some(c)
}

fn mana_prod(body: &str) -> Option<ManaProd> {
    let b = body.trim();
    re!(FIXED, r"^(\{[wubrgc]\})+$");
    re!(
        ONE_OF,
        r"^(\{[wubrgc]\})(?:, (\{[wubrgc]\}))*,? or (\{[wubrgc]\})$"
    );
    re!(SYM, r"\{([wubrgc])\}");
    if FIXED.is_match(b) {
        return Some(ManaProd::Fixed(
            SYM.captures_iter(b)
                .filter_map(|c| ManaType::from_letter(&c[1].to_ascii_uppercase()))
                .collect(),
        ));
    }
    if ONE_OF.is_match(b) {
        let v: Vec<ManaType> = SYM
            .captures_iter(b)
            .filter_map(|c| ManaType::from_letter(&c[1].to_ascii_uppercase()))
            .collect();
        return Some(ManaProd::OneOf(ManaTypeSet::of(&v)));
    }
    match b {
        "one mana of any color" => {
            return Some(ManaProd::OneOf(ManaTypeSet::of(&ManaType::COLORS)))
        }
        "one mana of any color in your commander's color identity" => {
            return Some(ManaProd::CommanderIdentity)
        }
        _ => {}
    }
    re!(ONE_COLOR, r"^(two|three|four|five) mana of any one color$");
    re!(
        COMBO,
        r"^(two|three|four|five) mana in any combination of colors$"
    );
    if let Some(c) = ONE_COLOR.captures(b) {
        return Some(ManaProd::AnyOneColor(number(&c[1])? as u32));
    }
    if let Some(c) = COMBO.captures(b) {
        return Some(ManaProd::AnyCombination(number(&c[1])? as u32));
    }
    None
}

fn trigger_event(head: &str) -> Option<TriggerEvent> {
    let h = head.trim();
    re!(CAST, r"^whenever you cast (?:a|an) (.+?) spell$");
    re!(
        ENTERS_OTHER,
        r"^whenever (?:a|an|another) (.+?) (?:you control )?enters(?: the battlefield)?(?: under your control)?$"
    );
    re!(DIES_OTHER, r"^whenever (?:a|an|another) (.+?) dies$");
    Some(match h {
        "when ~ enters"
        | "when ~ enters the battlefield"
        | "whenever ~ enters"
        | "whenever ~ enters the battlefield" => TriggerEvent::EntersSelf,
        "when ~ dies" | "whenever ~ dies" => TriggerEvent::DiesSelf,
        "whenever ~ attacks" => TriggerEvent::AttacksSelf,
        "whenever ~ deals combat damage to a player" => TriggerEvent::CombatDamageToPlayerSelf,
        "at the beginning of your upkeep" => TriggerEvent::UpkeepYours,
        "at the beginning of your end step" => TriggerEvent::EndStepYours,
        "whenever a land you control enters"
        | "whenever a land enters the battlefield under your control"
        | "landfall — whenever a land you control enters"
        | "landfall — whenever a land enters the battlefield under your control" => {
            TriggerEvent::LandfallYours
        }
        _ => {
            if let Some(c) = CAST.captures(h) {
                return Some(TriggerEvent::YouCast(selector(&c[1])?));
            }
            if let Some(c) = ENTERS_OTHER.captures(h) {
                let other = h.contains("another");
                let mut sel = selector(&c[1])?;
                sel.other = other;
                if sel.controller.is_none()
                    && (h.contains("you control") || h.contains("under your control"))
                {
                    sel.controller = Some(Who::You);
                }
                return Some(TriggerEvent::Enters(sel));
            }
            if let Some(c) = DIES_OTHER.captures(h) {
                let mut sel = selector(&c[1])?;
                sel.other = h.contains("another");
                return Some(TriggerEvent::Dies(sel));
            }
            return None;
        }
    })
}

/// Parse one rules line (lowercased, `~` substituted). `is_spell_face`: instant/sorcery face.
pub fn line(l: &str, is_spell_face: bool) -> Option<Vec<Parsed>> {
    let l = l.trim();
    let base = crate::behavior::parse_line_v0(l);
    if base.is_some() {
        return base;
    }
    // Ability words: "Landfall — Whenever ..." keep the text after the dash for triggers.
    re!(ABILITY_WORD, r"^([a-z' ]+) — (.+)$");
    let l_body = match ABILITY_WORD.captures(l) {
        Some(c) if !l.starts_with("choose") && !l.starts_with("landfall") => c[2].to_string(),
        _ => l.to_string(),
    };
    let l = l_body.as_str();
    match l {
        "devoid" | "~ can't be countered." => return Some(vec![Parsed::NoOp]),
        "~ can't block." => {
            let mut k = KeywordSet::default();
            k.insert(Keyword::CantBlock);
            return Some(vec![Parsed::Keywords(k)]);
        }
        "~ attacks each combat if able." => return Some(vec![Parsed::MustAttack]),
        "~ can't be blocked." => {
            let mut k = KeywordSet::default();
            k.insert(Keyword::CantBeBlocked);
            return Some(vec![Parsed::Keywords(k)]);
        }
        "prowess" => {
            return Some(vec![Parsed::Trigger(TriggerDef {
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
                text: "prowess".into(),
                modes: vec![],
                once_per_turn: false,
            })])
        }
        _ => {}
    }
    re!(FLASHBACK, r"^flashback (\{[^ ]+)$");
    if let Some(c) = FLASHBACK.captures(l) {
        return Some(vec![Parsed::Flashback(
            ManaCost::parse(&c[1].to_ascii_uppercase()).ok()?,
        )]);
    }
    // Cycling {N}: activated from hand.
    re!(CYCLING, r"^cycling (\{[^ ]+)$");
    if let Some(c) = CYCLING.captures(l) {
        let cost = ManaCost::parse(&c[1].to_ascii_uppercase()).ok()?;
        return Some(vec![Parsed::Ability(AbilityDef {
            cost: CostDef {
                mana: Some(cost),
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
            text: l.into(),
        })]);
    }
    // Static: cost reduction.
    re!(
        REDUCE,
        r"^(.*?)spells you cast cost \{(\d+)\} less to cast\.$"
    );
    if let Some(c) = REDUCE.captures(l) {
        let what = c[1].trim();
        let filter = if what.is_empty() {
            Selector::default()
        } else {
            selector(what)?
        };
        return Some(vec![Parsed::CostReduction(CostReduction {
            filter,
            generic: c[2].parse().ok()?,
            per: None,
            self_only: false,
            amount: None,
            condition: None,
        })]);
    }
    re!(AFFINITY, r"^affinity for (artifacts|creatures|equipment)$");
    if let Some(c) = AFFINITY.captures(l) {
        let per = Selector {
            controller: Some(Who::You),
            ..selector(&c[1])?
        };
        return Some(vec![Parsed::CostReduction(CostReduction {
            filter: Selector::default(),
            generic: 1,
            per: Some(per),
            self_only: true,
            amount: None,
            condition: None,
        })]);
    }
    re!(
        CDA,
        r"^~'s power and toughness are each equal to the number of (.+?) you control\.$"
    );
    if let Some(c) = CDA.captures(l) {
        return Some(vec![Parsed::Cda(Selector {
            controller: Some(Who::You),
            ..selector(&c[1])?
        })]);
    }
    re!(PER, r"^~ gets \+1/\+1 for each (.+?) you control\.$");
    if let Some(c) = PER.captures(l).filter(|c| !c[1].contains(" type")) {
        return Some(vec![Parsed::SelfPumpPer(Selector {
            controller: Some(Who::You),
            ..selector(&c[1])?
        })]);
    }
    re!(
        ETB_COUNTERS,
        r"^~ enters(?: the battlefield)? with (a|one|two|three|four|five|\d+) \+1/\+1 counters? on it\.$"
    );
    if let Some(c) = ETB_COUNTERS.captures(l) {
        return Some(vec![Parsed::EtbCounters(number(&c[1])?)]);
    }
    // Triggered abilities.
    re!(TRIG, r"^((?:when|whenever|at) [^,]+), (.+)$");
    if let Some(c) = TRIG.captures(l) {
        if let Some(ev) = trigger_event(&c[1]) {
            let mut targets = vec![];
            let mut body = c[2].to_string();
            let mut optional_wrap = false;
            if let Some(b) = body.strip_prefix("you may ") {
                if !b.starts_with("put a land") {
                    optional_wrap = true;
                    body = b.to_string();
                }
            }
            let mut effs = effects(&body, &mut targets)?;
            if optional_wrap {
                effs = vec![Effect::May { effects: effs }];
            }
            return Some(vec![Parsed::Trigger(TriggerDef {
                condition: None,
                event: ev,
                targets,
                effects: effs,
                text: l.into(),
                modes: vec![],
                once_per_turn: false,
            })]);
        }
        return None;
    }
    // Activated abilities: "COSTS: EFFECT."
    if let Some((costs, eff)) = l.split_once(": ") {
        if costs.contains('{')
            || costs.starts_with("sacrifice")
            || costs.starts_with("tap ")
            || costs.starts_with("pay ")
            || costs.starts_with("discard")
        {
            let cost = parse_costs(costs)?;
            let mut eff = eff.trim().to_string();
            let sorcery = eff.ends_with(" activate only as a sorcery.");
            if sorcery {
                eff = eff
                    .trim_end_matches(" activate only as a sorcery.")
                    .to_string();
            }
            // Mana abilities with non-standard costs.
            if let Some(body) = eff.strip_prefix("add ") {
                let body = body.trim_end_matches('.');
                let prod = mana_prod(body)?;
                // Only generic mana input costs ("{1}, {T}: Add ...") are supported.
                let input = match &cost.mana {
                    None => 0,
                    Some(m)
                        if m.symbols
                            .iter()
                            .all(|s| matches!(s, mtg_cards::ManaSymbol::Generic(_)))
                            && cost.tap =>
                    {
                        m.mana_value()
                    }
                    Some(_) => return None,
                };
                if cost.pay_life > 0 && !cost.tap
                    || cost.discard_self
                    || cost.sacrifice_other.is_some()
                    || cost.discard_cards > 0
                {
                    return None;
                }
                return Some(vec![Parsed::Mana(
                    ManaAbilityDef {
                        tap: cost.tap,
                        life: cost.pay_life,
                        prod,
                        sacrifice: cost.sacrifice_self,
                        tap_others: cost.tap_others.clone(),
                        sacrifice_other: None,
                        side: vec![],
                        input_generic: input,
                        condition: None,
                        scale: None,
                    },
                    None,
                )]);
            }
            let mut targets = vec![];
            let effs = effects(&eff, &mut targets)?;
            // "Discard ~" costs (channel, cycling-like) are activated from the hand.
            let zone = if cost.discard_self {
                AbilityZone::Hand
            } else {
                AbilityZone::Battlefield
            };
            return Some(vec![Parsed::Ability(AbilityDef {
                cost,
                sorcery_speed: sorcery,
                zone,
                targets,
                effects: effs,
                text: l.into(),
            })]);
        }
    }
    // Spell text on instants and sorceries.
    if is_spell_face {
        let mut targets = vec![];
        if let Some(effs) = effects(l, &mut targets) {
            return Some(vec![Parsed::Spell(SpellDef {
                targets,
                effects: effs,
                modes: vec![],
                choose: 0,
            })]);
        }
    }
    None
}
