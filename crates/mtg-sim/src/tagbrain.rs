//! Tag brain: a secondary, data-driven play-intelligence layer (pilot layer "1b").
//!
//! It never reads card names. Each card gets descriptive play tags from four sources: role tags
//! (tags-v1), facts from the compiled script, Forge's AI hints, and text sniffing of lines the
//! engine does not implement. A knowledge base of rules (data/play-knowledge.json, plus optional
//! learned weights) scores a candidate play from those tags and the current game state. The
//! heuristic pilot blends this score with its own according to how well it understands the card:
//! a light nudge for exactly scripted cards, the main signal for stubs and generic choices.
use mtg_cards::CardType;
use mtg_engine::behavior::{ActivatedDef, CardDef, Keyword, LineStatus, StaticDef, Tier};
use mtg_engine::script::{Effect, PlayerRef, TriggerEvent};
use mtg_engine::view::InfoSetView;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const TAG_BRAIN_VERSION: &str = "tagbrain-2";

/// Derive the play tags of a card definition.
pub fn play_tags(d: &CardDef) -> BTreeSet<String> {
    let mut t: BTreeSet<String> = d.tags.iter().cloned().collect();
    let f = d.front();
    let tl = &f.type_line;
    for (ct, name) in [
        (CardType::Creature, "creature"),
        (CardType::Artifact, "artifact"),
        (CardType::Enchantment, "enchantment"),
        (CardType::Planeswalker, "planeswalker"),
        (CardType::Instant, "instant"),
        (CardType::Sorcery, "sorcery"),
        (CardType::Land, "land"),
        (CardType::Battle, "battle"),
    ] {
        if tl.has(ct) {
            t.insert(format!("type:{name}"));
        }
    }
    if tl.has(CardType::Instant) || tl.has(CardType::Sorcery) {
        t.insert("type:instant_or_sorcery".into());
    }
    if tl.has_super(mtg_cards::Supertype::Legendary) {
        t.insert("type:legendary".into());
    }
    if tl.has_sub("Equipment") {
        t.insert("equipment".into());
    }
    if tl.has_sub("Aura") {
        t.insert("aura".into());
    }
    let mv = f.mana_cost.mana_value();
    t.insert(match mv {
        0 | 1 => "mv:0-1".into(),
        2 => "mv:2".into(),
        3 => "mv:3".into(),
        4 => "mv:4".into(),
        5 => "mv:5".into(),
        _ => "mv:6+".into(),
    });
    if mv <= 2 {
        t.insert("cheap".into());
    }
    if mv >= 6 {
        t.insert("expensive".into());
    }
    if f.mana_cost.x_count() > 0 {
        t.insert("x_spell".into());
    }
    if tl.has(CardType::Instant) || f.keywords.has(Keyword::Flash) {
        t.insert("instant_speed".into());
    }
    if f.power.unwrap_or(0) >= 5 {
        t.insert("big_body".into());
    }
    for (k, name) in [
        (Keyword::Flying, "evasion"),
        (Keyword::Trample, "evasion"),
        (Keyword::Menace, "evasion"),
        (Keyword::CantBeBlocked, "evasion"),
        (Keyword::Haste, "haste"),
        (Keyword::Lifelink, "lifelink"),
        (Keyword::Deathtouch, "deathtouch"),
        (Keyword::DoubleStrike, "double_strike"),
        (Keyword::Indestructible, "resilient"),
        (Keyword::Hexproof, "resilient"),
        (Keyword::Vigilance, "vigilance"),
        (Keyword::Defender, "defender"),
    ] {
        if f.keywords.has(k) {
            t.insert(name.into());
        }
    }
    // Script facts.
    for tr in &f.triggers {
        let name = match &tr.event {
            TriggerEvent::EntersSelf => "etb",
            TriggerEvent::YouCast(_) | TriggerEvent::AnyCast(_) => "cast_payoff",
            TriggerEvent::Dies(_) => "death_payoff",
            TriggerEvent::DiesSelf => "dies_value",
            TriggerEvent::LandfallYours => "landfall_payoff",
            TriggerEvent::AttacksSelf | TriggerEvent::AttachedAttacks => "attack_trigger",
            TriggerEvent::CombatDamageToPlayerSelf
            | TriggerEvent::CombatDamageToPlayer(_)
            | TriggerEvent::AttachedCombatDamageToPlayer => "combat_damage_trigger",
            TriggerEvent::UpkeepYours
            | TriggerEvent::UpkeepEach
            | TriggerEvent::EndStepYours
            | TriggerEvent::BeginCombatYours => "recurring_value",
            TriggerEvent::Enters(_) => "enters_payoff",
            TriggerEvent::OpponentCasts(_) | TriggerEvent::OpponentDraws => "tax_engine",
            TriggerEvent::AttachedDies => "dies_value",
            TriggerEvent::Chapter(_)
            | TriggerEvent::PrecombatMainYours
            | TriggerEvent::EndStepEach
            | TriggerEvent::StepOf { .. } => "recurring_value",
            TriggerEvent::YouAttack | TriggerEvent::BlocksSelf => "attack_trigger",
            TriggerEvent::YouGainLife => "lifegain_payoff",
            TriggerEvent::YouDraw(_) => "draw_payoff",
            TriggerEvent::BlockedSelf | TriggerEvent::Attacks(_) => "attack_trigger",
            TriggerEvent::DamageToPlayerSelfAny
            | TriggerEvent::CombatDamageOnce(_)
            | TriggerEvent::CombatDamageSelfTo { .. }
            | TriggerEvent::Damage { .. } => "combat_damage_trigger",
            TriggerEvent::BlockPair { .. } => "attack_trigger",
            TriggerEvent::YouCastTargetingSelf(_) => "cast_payoff",
            TriggerEvent::CycledSelf => "dies_value",
            TriggerEvent::BecomesTappedSelf => "attack_trigger",
            TriggerEvent::MonstrousSelf => "etb",
            TriggerEvent::AttackWith { .. } | TriggerEvent::AttacksAlone(_) => "attack_trigger",
            TriggerEvent::LeavesSelf(_) => "dies_value",
            TriggerEvent::Leaves { .. } => "death_payoff",
            TriggerEvent::BecomesTargetSelf { .. } => "protection",
            TriggerEvent::Kw(_) => "etb",
        };
        t.insert(name.into());
        if !matches!(tr.event, TriggerEvent::EntersSelf | TriggerEvent::DiesSelf) {
            t.insert("engine".into());
        }
    }
    for st in &f.statics {
        match st {
            StaticDef::Anthem { .. } => {
                t.insert("anthem".into());
            }
            StaticDef::Attached { .. } => {
                t.insert("attachment_bonus".into());
            }
            StaticDef::GrantMana { .. } => {
                t.insert("ramp".into());
            }
            _ => {}
        }
    }
    if !f.cost_reductions.is_empty() {
        t.insert("cost_reducer".into());
        t.insert("engine".into());
    }
    if f.activated.iter().any(|a| matches!(a, ActivatedDef::Ability(ab) if ab.cost.mana.is_some() && ab.zone == mtg_engine::script::AbilityZone::Battlefield)) {
        t.insert("mana_sink".into());
    }
    if let Some(sp) = &f.spell {
        let all: Vec<&Effect> = sp
            .effects
            .iter()
            .chain(sp.modes.iter().flat_map(|m| m.1.iter()))
            .collect();
        if !sp.modes.is_empty() {
            t.insert("modal".into());
        }
        for e in all {
            match e {
                Effect::Draw {
                    who: PlayerRef::EachPlayer,
                    ..
                }
                | Effect::Discard {
                    who: PlayerRef::EachPlayer,
                    ..
                } => {
                    t.insert("symmetric".into());
                }
                Effect::Destroy {
                    what: mtg_engine::script::ObjRef::Each(s),
                }
                | Effect::Exile {
                    what: mtg_engine::script::ObjRef::Each(s),
                } if s.controller.is_none() => {
                    t.insert("symmetric".into());
                    t.insert("sweeper".into());
                }
                _ => {}
            }
        }
    }
    // Text sniffing for inert lines.
    let mut inert = String::new();
    for face in &d.faces {
        for l in &face.lines {
            if l.status == LineStatus::Unparsed {
                inert.push_str(&l.text.to_lowercase());
                inert.push('\n');
            }
        }
    }
    if !inert.is_empty() {
        for (needle, tag) in [
            ("whenever you cast", "cast_payoff"),
            ("dies", "death_payoff"),
            ("landfall", "landfall_payoff"),
            ("land you control enters", "landfall_payoff"),
            ("+1/+1 counter", "counters"),
            ("sacrifice", "sacrifice_theme"),
            ("graveyard", "graveyard_theme"),
            ("token", "token_maker"),
            ("draw", "draw"),
            ("additional combat", "extra_combat"),
            ("copy", "copy"),
            ("untap", "untapper"),
            ("hexproof", "protection"),
            ("indestructible", "protection"),
            ("you win the game", "win_con_candidate"),
            ("each opponent loses", "drain"),
            ("search your library", "tutor"),
            ("creatures you control get", "anthem"),
            ("can't be blocked", "evasion"),
            ("whenever", "engine"),
            ("at the beginning of", "recurring_value"),
        ] {
            if inert.contains(needle) {
                t.insert(tag.into());
                t.insert(format!("text:{tag}"));
            }
        }
    }
    // Descriptive tags from the whole rules text (any fidelity): what the card does, for
    // situational rules that do not depend on whether the engine executes it.
    let mut all_text = String::new();
    for face in &d.faces {
        for l in &face.lines {
            all_text.push_str(&l.text.to_lowercase());
            all_text.push('\n');
        }
    }
    for (needle, tag) in [
        ("prevent all combat damage", "fog"),
        (" life:", "pay_life"),
        ("pay 1 life", "pay_life"),
        ("pay 2 life", "pay_life"),
        ("mill", "mill"),
        ("you gain ", "lifegain"),
        ("an additional combat", "extra_combat"),
        ("extra turn", "extra_turn"),
        ("each opponent loses", "drain"),
        ("proliferate", "counters"),
        ("+1/+1 counter", "counters"),
    ] {
        if all_text.contains(needle) {
            t.insert(tag.into());
        }
    }
    crate::tagspec::specific_tags(d, &mut t);
    t.insert(match d.tier {
        Tier::A => "fidelity:exact".into(),
        Tier::B => "fidelity:approximate".into(),
        Tier::C => "fidelity:stub".into(),
        Tier::X => "fidelity:unsupported".into(),
    });
    t
}

/// Numeric features of the game state from the deciding player's view.
pub fn features(
    view: &InfoSetView,
    defs: &[CardDef],
    tags_of: &dyn Fn(u32) -> BTreeSet<String>,
) -> (BTreeMap<String, f64>, BTreeMap<String, f64>) {
    let me = view.me;
    let mut f: BTreeMap<String, f64> = BTreeMap::new();
    let mine: Vec<_> = view
        .battlefield
        .iter()
        .filter(|o| o.controller == me)
        .collect();
    let is = |o: &mtg_engine::view::ObjectView, ct: CardType| {
        defs[o.def as usize].front().type_line.has(ct)
    };
    let me_p = &view.players[me as usize];
    f.insert("turn".into(), me_p.turns_taken as f64);
    f.insert("my_turn".into(), (view.active == me) as u8 as f64);
    f.insert(
        "main1".into(),
        (view.step == mtg_engine::Step::Main1) as u8 as f64,
    );
    f.insert(
        "main2".into(),
        (view.step == mtg_engine::Step::Main2) as u8 as f64,
    );
    f.insert(
        "end_step".into(),
        (view.step == mtg_engine::Step::End) as u8 as f64,
    );
    f.insert(
        "lands".into(),
        mine.iter().filter(|o| is(o, CardType::Land)).count() as f64,
    );
    f.insert("mana".into(), view.mana_available as f64);
    f.insert("hand".into(), view.my_hand.len() as f64);
    f.insert(
        "hand_lands".into(),
        view.my_hand
            .iter()
            .filter(|o| defs[o.def as usize].front().type_line.has(CardType::Land))
            .count() as f64,
    );
    f.insert(
        "my_creatures".into(),
        mine.iter().filter(|o| is(o, CardType::Creature)).count() as f64,
    );
    let my_power: i32 = mine
        .iter()
        .filter(|o| is(o, CardType::Creature))
        .map(|o| o.power.max(0))
        .sum();
    f.insert("my_power".into(), my_power as f64);
    f.insert(
        "my_artifacts".into(),
        mine.iter().filter(|o| is(o, CardType::Artifact)).count() as f64,
    );
    f.insert(
        "my_enchantments".into(),
        mine.iter().filter(|o| is(o, CardType::Enchantment)).count() as f64,
    );
    f.insert(
        "my_tokens".into(),
        mine.iter()
            .filter(|o| defs[o.def as usize].is_token)
            .count() as f64,
    );
    f.insert(
        "my_graveyard".into(),
        view.graveyards
            .get(me as usize)
            .map(|g| g.len())
            .unwrap_or(0) as f64,
    );
    f.insert("library".into(), me_p.library_size as f64);
    f.insert("life".into(), me_p.life as f64);
    f.insert(
        "commander_out".into(),
        mine.iter().any(|o| o.is_commander) as u8 as f64,
    );
    let opps: Vec<_> = view
        .players
        .iter()
        .filter(|p| p.id != me && !p.lost)
        .collect();
    f.insert("opponents".into(), opps.len() as f64);
    f.insert(
        "opponents_active".into(),
        opps.iter()
            .any(|p| p.kind == mtg_engine::PlayerKind::Active) as u8 as f64,
    );
    f.insert(
        "min_opp_life".into(),
        opps.iter().map(|p| p.life).min().unwrap_or(0) as f64,
    );
    let opp_power = |pid: u8| -> i32 {
        view.battlefield
            .iter()
            .filter(|o| {
                o.controller == pid
                    && defs[o.def as usize]
                        .front()
                        .type_line
                        .has(CardType::Creature)
            })
            .map(|o| o.power.max(0))
            .sum()
    };
    let opp_creatures = |pid: u8| -> usize {
        view.battlefield
            .iter()
            .filter(|o| {
                o.controller == pid
                    && defs[o.def as usize]
                        .front()
                        .type_line
                        .has(CardType::Creature)
            })
            .count()
    };
    let max_opp_power = opps.iter().map(|p| opp_power(p.id)).max().unwrap_or(0);
    f.insert("opp_power_max".into(), max_opp_power as f64);
    f.insert(
        "opp_creatures_max".into(),
        opps.iter().map(|p| opp_creatures(p.id)).max().unwrap_or(0) as f64,
    );
    f.insert(
        "opp_creatures_total".into(),
        opps.iter().map(|p| opp_creatures(p.id)).sum::<usize>() as f64,
    );
    f.insert(
        "opp_hand_max".into(),
        opps.iter().map(|p| p.hand_size).max().unwrap_or(0) as f64,
    );
    f.insert("board_diff".into(), (my_power - max_opp_power) as f64);
    f.insert("stack".into(), view.stack.len() as f64);
    f.insert(
        "opp_spell_on_stack".into(),
        view.stack
            .last()
            .map(|o| (o.controller != me) as u8)
            .unwrap_or(0) as f64,
    );
    // Game phase (see phase.rs).
    let ph = crate::phase::assess(view, defs);
    f.insert("phase".into(), ph.phase.index() as f64);
    f.insert("phase_score".into(), ph.score);
    f.insert("closing".into(), ph.closing as u8 as f64);
    f.insert("pressure".into(), ph.pressure as u8 as f64);
    f.insert("my_clock".into(), ph.my_clock);
    // Counts of my permanents (and hand cards) carrying each tag, for synergy rules.
    let mut board: BTreeMap<String, f64> = BTreeMap::new();
    for o in &mine {
        for t in tags_of(o.def) {
            *board.entry(t).or_default() += 1.0;
        }
    }
    for o in &view.my_hand {
        for t in tags_of(o.def) {
            *board.entry(format!("hand:{t}")).or_default() += 1.0;
        }
    }
    (f, board)
}

/// A knowledge-base rule. Ranges are inclusive `[min, max]`; `null` means unbounded.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    /// cast | activate | land (empty = any).
    #[serde(default)]
    pub applies: Vec<String>,
    /// The card must have all of these tags.
    #[serde(default)]
    pub all: Vec<String>,
    /// ... and at least one of these (if given).
    #[serde(default)]
    pub any: Vec<String>,
    /// ... and none of these.
    #[serde(default)]
    pub none: Vec<String>,
    /// Game-state conditions on features.
    #[serde(default)]
    pub when: BTreeMap<String, (Option<f64>, Option<f64>)>,
    /// Conditions on counts of my permanents with a tag (`hand:<tag>` for cards in hand).
    #[serde(default)]
    pub board: BTreeMap<String, (Option<f64>, Option<f64>)>,
    pub score: f64,
    /// Scale the score by a feature or board tag count, capped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_cap: Option<f64>,
    pub why: String,
    /// "rule" (hand-written) or "learned" (from counterfactual rollouts).
    #[serde(default = "rule_source")]
    pub source: String,
}

fn rule_source() -> String {
    "rule".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeBase {
    pub version: String,
    pub rules: Vec<Rule>,
}

impl KnowledgeBase {
    /// The bundled knowledge base, plus `$MTG_TESTER_KNOWLEDGE` (extra rules) and the learned
    /// weights file `$MTG_TESTER_DATA/learned-tag-weights.json` if present.
    pub fn load_default() -> KnowledgeBase {
        let mut kb: KnowledgeBase =
            serde_json::from_str(include_str!("../../../data/play-knowledge.json"))
                .expect("data/play-knowledge.json parses");
        if let Ok(p) = std::env::var("MTG_TESTER_KNOWLEDGE") {
            if let Ok(text) = std::fs::read_to_string(&p) {
                if let Ok(extra) = serde_json::from_str::<KnowledgeBase>(&text) {
                    kb.rules.extend(extra.rules);
                }
            }
        }
        let learned = mtg_cards::data_dir().join("learned-tag-weights.json");
        if let Ok(text) = std::fs::read_to_string(learned) {
            if let Ok(extra) = serde_json::from_str::<KnowledgeBase>(&text) {
                kb.rules.extend(extra.rules);
            }
        }
        kb
    }
}

fn in_range(v: f64, r: &(Option<f64>, Option<f64>)) -> bool {
    r.0.map(|m| v >= m).unwrap_or(true) && r.1.map(|m| v <= m).unwrap_or(true)
}

#[derive(Debug, Clone, Default)]
pub struct BrainScore {
    pub score: f64,
    pub fired: Vec<(String, f64)>,
}

impl BrainScore {
    pub fn explain(&self, n: usize) -> String {
        let mut v = self.fired.clone();
        v.sort_by(|a, b| b.1.abs().partial_cmp(&a.1.abs()).unwrap());
        v.iter()
            .take(n)
            .map(|(id, s)| format!("{id} {s:+.1}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Score a candidate play of a card with these tags.
pub fn score(
    kb: &KnowledgeBase,
    kind: &str,
    tags: &BTreeSet<String>,
    feats: &BTreeMap<String, f64>,
    board: &BTreeMap<String, f64>,
    extra: &BTreeMap<String, f64>,
) -> BrainScore {
    let mut out = BrainScore::default();
    let get = |k: &str| -> f64 {
        extra
            .get(k)
            .or_else(|| feats.get(k))
            .copied()
            .unwrap_or_else(|| board.get(k).copied().unwrap_or(0.0))
    };
    for r in &kb.rules {
        if !r.applies.is_empty() && !r.applies.iter().any(|a| a == kind) {
            continue;
        }
        if !r.all.iter().all(|t| tags.contains(t))
            || (!r.any.is_empty() && !r.any.iter().any(|t| tags.contains(t)))
            || r.none.iter().any(|t| tags.contains(t))
        {
            continue;
        }
        if !r.when.iter().all(|(k, range)| in_range(get(k), range)) {
            continue;
        }
        if !r
            .board
            .iter()
            .all(|(k, range)| in_range(board.get(k).copied().unwrap_or(0.0), range))
        {
            continue;
        }
        let mut s = r.score;
        if let Some(p) = &r.per {
            let mut m = get(p);
            if let Some(c) = r.per_cap {
                m = m.min(c);
            }
            s *= m;
        }
        if s != 0.0 {
            out.score += s;
            out.fired.push((r.id.clone(), s));
        }
    }
    out
}
