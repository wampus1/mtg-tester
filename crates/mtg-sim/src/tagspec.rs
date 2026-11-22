//! Specific and conditional play tags.
//!
//! - Specific tags describe what a card does in detail, read from its compiled script:
//!   `removal:creature`, `removal:exile`, `burn:3`, `tokens:2`, `tutor:land`, `payoff:landfall`.
//!   The context of an effect is part of the tag where it matters: `etb:draw` (enters trigger),
//!   `ability:removal` (activated ability), `dies:tokens` (death trigger).
//! - Conditional (situational) tags start with `now:` and are computed for each decision from
//!   the game state: `now:lethal`, `now:no_target`, `now:sweeper_favorable`. They let rules and
//!   learning react to whether the card's function matters right now.
//! No card names are read.
use mtg_cards::CardType;
use mtg_engine::behavior::{ActivatedDef, CardDef, StaticDef};
use mtg_engine::script::{
    Amount, Effect, ObjRef, PlayerRef, SearchDest, TargetKind, TargetSpec, TriggerEvent, Who,
};
use mtg_engine::view::InfoSetView;
use std::collections::BTreeSet;

fn fixed(a: &Amount) -> Option<i32> {
    match a {
        Amount::N(n) => Some(*n),
        _ => None,
    }
}

fn bucket(n: i32) -> String {
    match n {
        i32::MIN..=1 => "1".into(),
        2 => "2".into(),
        3 => "3".into(),
        4..=5 => "4-5".into(),
        _ => "6+".into(),
    }
}

/// The permanent kind a target spec or selector aims at.
fn kind_of_types(types: &[CardType]) -> &'static str {
    if types.is_empty() {
        return "permanent";
    }
    if types.len() > 1 {
        return "permanent";
    }
    match types[0] {
        CardType::Creature => "creature",
        CardType::Artifact => "artifact",
        CardType::Enchantment => "enchantment",
        CardType::Planeswalker => "planeswalker",
        CardType::Land => "land",
        _ => "permanent",
    }
}

fn target_kind(t: Option<&TargetSpec>) -> &'static str {
    match t {
        None => "permanent",
        Some(t) => match t.kind {
            TargetKind::AnyTarget => "any",
            TargetKind::Player | TargetKind::Opponent => "player",
            TargetKind::Spell => "spell",
            TargetKind::GraveyardCard => "graveyard",
            TargetKind::Permanent => kind_of_types(&t.filter.any_type),
        },
    }
}

/// Tags for a list of effects; `ctx` prefixes them (`etb`, `ability`, ... or empty for spells).
fn effect_tags(effs: &[Effect], targets: &[TargetSpec], ctx: &str, out: &mut BTreeSet<String>) {
    let mut raw = vec![];
    raw_effect_tags(effs, targets, &mut raw);
    // What an ability or trigger does describes the card, but interaction from an ability is
    // not a removal *spell*: those tags stay prefixed only (`ability:removal`).
    const SPELL_ONLY: &[&str] = &[
        "removal",
        "sweeper",
        "burn",
        "counterspell",
        "edict",
        "bounce",
    ];
    for t in raw {
        if ctx.is_empty() {
            out.insert(t);
        } else {
            let head = t.split(':').next().unwrap_or("");
            if !SPELL_ONLY.contains(&head) {
                out.insert(t.clone());
            }
            out.insert(format!("{ctx}:{t}"));
        }
    }
}

fn raw_effect_tags(effs: &[Effect], targets: &[TargetSpec], v: &mut Vec<String>) {
    for e in effs {
        let mut add = |t: String| v.push(t);
        match e {
            Effect::Draw { who, n } => {
                add("draw".into());
                if let Some(k) = fixed(n) {
                    add(format!("draw:{}", bucket(k)));
                }
                if *who == PlayerRef::EachPlayer {
                    add("draw:symmetric".into());
                }
            }
            Effect::Discard { who, .. } => match who {
                PlayerRef::You => add("discard:self".into()),
                _ => add("discard:opponent".into()),
            },
            Effect::GainLife { who, .. } if *who != PlayerRef::You => {
                add("lifegain:opponent".into())
            }
            Effect::GainLife { n, .. } => {
                add("lifegain".into());
                if let Some(k) = fixed(n) {
                    add(format!("lifegain:{}", bucket(k)));
                }
            }
            Effect::LoseLife { who, n } | Effect::DamagePlayers { who, n } => {
                if *who != PlayerRef::You {
                    add("burn:face".into());
                    if matches!(who, PlayerRef::EachOpponent | PlayerRef::EachPlayer) {
                        add("drain".into());
                    }
                    if let Some(k) = fixed(n) {
                        add(format!("burn:{}", bucket(k)));
                    }
                }
            }
            Effect::DamageTarget { target, n } => {
                let k = target_kind(targets.get(*target as usize));
                add("burn".into());
                if let Some(v) = fixed(n) {
                    add(format!("burn:{}", bucket(v)));
                } else {
                    add("burn:x".into());
                }
                if k == "any" || k == "creature" {
                    add("removal".into());
                    add("removal:damage".into());
                    add("removal:creature".into());
                }
                if k == "any" || k == "player" {
                    add("burn:face".into());
                }
            }
            Effect::DamageEach { filter, .. } => {
                add("sweeper".into());
                add("sweeper:damage".into());
                if filter.controller == Some(Who::Opponents) {
                    add("sweeper:one_sided".into());
                }
            }
            Effect::Destroy { what } | Effect::Exile { what } | Effect::Bounce { what } => {
                let verb = match e {
                    Effect::Destroy { .. } => "destroy",
                    Effect::Exile { .. } => "exile",
                    _ => "bounce",
                };
                match what {
                    ObjRef::Target(i) => {
                        let k = target_kind(targets.get(*i as usize));
                        let own = targets
                            .get(*i as usize)
                            .map(|t| t.filter.controller == Some(Who::You))
                            .unwrap_or(false);
                        let returns = effs
                            .iter()
                            .any(|x| matches!(x, Effect::ReturnToBattlefield { .. }));
                        if own || returns {
                            add(if returns {
                                "flicker".into()
                            } else {
                                format!("own_{verb}")
                            });
                            continue;
                        }
                        if k == "graveyard" {
                            add("graveyard_hate".into());
                            continue;
                        }
                        if verb == "bounce" {
                            add("bounce".into());
                            add(format!("bounce:{k}"));
                        } else {
                            add("removal".into());
                            add(format!("removal:{k}"));
                            add(format!("removal:{verb}"));
                        }
                    }
                    ObjRef::Each(sel) => {
                        add("sweeper".into());
                        add(format!("sweeper:{}", kind_of_types(&sel.any_type)));
                        if verb != "destroy" {
                            add(format!("sweeper:{verb}"));
                        }
                        if sel.controller == Some(Who::Opponents) {
                            add("sweeper:one_sided".into());
                        }
                    }
                    ObjRef::This => add(format!("self_{verb}")),
                    _ => {}
                }
            }
            Effect::Sacrifice { who, .. } => {
                if *who != PlayerRef::You {
                    add("edict".into());
                    add("removal".into());
                } else {
                    add("sacrifice:self".into());
                }
            }
            Effect::CounterSpell { unless, .. } => {
                add("counterspell".into());
                if unless.is_some() {
                    add("counterspell:soft".into());
                }
            }
            Effect::CreateToken { token, n, .. } => {
                add("token_maker".into());
                if let Some(k) = fixed(n) {
                    add(format!("tokens:{}", bucket(k)));
                } else {
                    add("tokens:x".into());
                }
                let tl = token.type_line.to_lowercase();
                if tl.contains("creature") {
                    add("tokens:creature".into());
                    if token.power.unwrap_or(0) >= 3 {
                        add("tokens:big".into());
                    }
                } else if tl.contains("treasure") {
                    add("ramp".into());
                    add("ramp:treasure".into());
                } else if tl.contains("clue") || tl.contains("food") || tl.contains("blood") {
                    add("tokens:value".into());
                }
            }
            Effect::Search { filter, to, .. } => {
                let land = filter.any_type == vec![CardType::Land];
                match (land, to) {
                    (true, SearchDest::Battlefield { .. }) => {
                        add("ramp".into());
                        add("ramp:land".into());
                    }
                    (true, _) => add("tutor:land".into()),
                    (false, _) => {
                        add("tutor".into());
                        add(format!("tutor:{}", kind_of_types(&filter.any_type)));
                        if matches!(to, SearchDest::Battlefield { .. }) {
                            add("tutor:to_battlefield".into());
                        }
                    }
                }
            }
            Effect::PutLandFromHand { .. } | Effect::ExtraLandPlays { .. } => {
                add("ramp".into());
                add("ramp:land".into());
            }
            Effect::AddMana { .. } => add("ritual".into()),
            Effect::Scry { .. } | Effect::Surveil { .. } => add("selection".into()),
            Effect::Dig { .. } | Effect::DigEx { .. } => {
                add("selection".into());
                add("draw".into());
            }
            Effect::Mill { who, .. } => {
                if *who == PlayerRef::You {
                    add("self_mill".into());
                } else {
                    add("mill".into());
                }
            }
            Effect::AddCounters {
                what,
                kind: mtg_engine::state::CounterKind::MinusOne,
                ..
            } => {
                add(if matches!(what, ObjRef::Each(_)) {
                    "sweeper:creature".into()
                } else {
                    "removal:creature".into()
                });
            }
            Effect::AddCounters { what, .. } | Effect::AddNamedCounters { what, .. } => {
                add("counters".into());
                if matches!(what, ObjRef::Each(_)) {
                    add("team_pump".into());
                }
            }
            Effect::Pump { what, .. } | Effect::PumpBy { what, .. } => match what {
                ObjRef::Each(_) => add("team_pump".into()),
                _ => add("pump".into()),
            },
            Effect::ReturnFromGraveyard { to, .. } => match to {
                SearchDest::Battlefield { .. } => add("reanimation".into()),
                _ => add("recursion".into()),
            },
            Effect::ReturnToBattlefield { .. } => add("flicker".into()),
            Effect::Animate { .. } => add("animate".into()),
            Effect::Regenerate { .. } => add("protection:regenerate".into()),
            Effect::Tap { .. } => add("tapper".into()),
            Effect::Untap { .. } => add("untapper".into()),
            Effect::ExileGraveyard { .. } => add("graveyard_hate".into()),
            Effect::May { effects }
            | Effect::Unless { effects, .. }
            | Effect::PayThen { effects, .. } => raw_effect_tags(effects, targets, v),
            _ => {}
        }
    }
}

/// Specific tags of a card: effects of its spell, triggers (by event) and activated abilities,
/// mana abilities, keywords and costs.
pub fn specific_tags(d: &CardDef, out: &mut BTreeSet<String>) {
    let f = d.front();
    if let Some(sp) = &f.spell {
        effect_tags(&sp.effects, &sp.targets, "", out);
        for (t, e) in &sp.modes {
            effect_tags(e, t, "", out);
        }
        if !sp.modes.is_empty() {
            out.insert("modal".into());
        }
    }
    for tr in &f.triggers {
        let ctx = match &tr.event {
            TriggerEvent::EntersSelf => "etb",
            TriggerEvent::DiesSelf => "dies",
            TriggerEvent::AttacksSelf | TriggerEvent::Attacks(_) => "attack",
            TriggerEvent::CombatDamageToPlayerSelf
            | TriggerEvent::CombatDamageToPlayer(_)
            | TriggerEvent::CombatDamageOnce(_)
            | TriggerEvent::DamageToPlayerSelfAny
            | TriggerEvent::CombatDamageSelfTo { .. } => "combat_damage",
            TriggerEvent::UpkeepYours
            | TriggerEvent::EndStepYours
            | TriggerEvent::PrecombatMainYours => "each_turn",
            TriggerEvent::Chapter(_) => "chapter",
            _ => "trigger",
        };
        effect_tags(&tr.effects, &tr.targets, ctx, out);
        let payoff = match &tr.event {
            TriggerEvent::LandfallYours => Some("payoff:landfall".to_string()),
            TriggerEvent::YouCast(sel) => Some(format!(
                "payoff:cast:{}",
                if sel.any_type.contains(&CardType::Instant)
                    || sel.any_type.contains(&CardType::Sorcery)
                {
                    "instant_sorcery"
                } else if sel.not_types.contains(&CardType::Creature) {
                    "noncreature"
                } else if sel.any_type.contains(&CardType::Creature) {
                    "creature"
                } else if sel.any_type.contains(&CardType::Artifact) {
                    "artifact"
                } else {
                    "any"
                }
            )),
            TriggerEvent::Enters(sel) => {
                Some(format!("payoff:enters:{}", kind_of_types(&sel.any_type)))
            }
            TriggerEvent::Dies(sel) => {
                Some(format!("payoff:death:{}", kind_of_types(&sel.any_type)))
            }
            TriggerEvent::YouGainLife => Some("payoff:lifegain".into()),
            TriggerEvent::YouDraw(_) => Some("payoff:draw".into()),
            TriggerEvent::Attacks(_) | TriggerEvent::CombatDamageOnce(_) => {
                Some("payoff:attack".into())
            }
            TriggerEvent::OpponentCasts(_) | TriggerEvent::OpponentDraws => {
                Some("payoff:opponents_act".into())
            }
            _ => None,
        };
        if let Some(p) = payoff {
            out.insert(p);
            out.insert("payoff".into());
        }
    }
    for a in &f.activated {
        match a {
            ActivatedDef::Equip { .. } => {
                out.insert("equip".into());
            }
            ActivatedDef::Ability(ab) => {
                effect_tags(&ab.effects, &ab.targets, "ability", out);
                if ab.cost.sacrifice_other.is_some() {
                    out.insert("sac_outlet".into());
                }
                if ab.cost.sacrifice_self {
                    out.insert("cost:sacrifice_self".into());
                }
                if ab.cost.tap && ab.cost.mana.is_none() {
                    out.insert("ability:free_tap".into());
                }
                if ab.cost.crew.is_some() {
                    out.insert("vehicle".into());
                }
            }
        }
    }
    let mut mana_units = 0usize;
    for m in &f.mana_abilities {
        let units = match &m.prod {
            mtg_engine::behavior::ManaProd::Fixed(v) => v.len(),
            mtg_engine::behavior::ManaProd::AnyOneColor(n)
            | mtg_engine::behavior::ManaProd::AnyCombination(n) => *n as usize,
            _ => 1,
        };
        mana_units = mana_units.max(units);
        if m.scale.is_some() {
            out.insert("ramp:scaling".into());
        }
    }
    if !f.mana_abilities.is_empty() && !f.type_line.has(CardType::Land) {
        out.insert("ramp".into());
        out.insert(
            if f.type_line.has(CardType::Creature) {
                "ramp:dork"
            } else if f.type_line.has(CardType::Artifact) {
                "ramp:rock"
            } else {
                "ramp:permanent"
            }
            .into(),
        );
        if mana_units >= 2 {
            out.insert("ramp:2plus".into());
        }
    }
    for st in &f.statics {
        match st {
            StaticDef::Anthem { .. }
            | StaticDef::Buff {
                scope: mtg_engine::behavior::BuffScope::Matching(_),
                ..
            } => {
                out.insert("team_pump".into());
                out.insert("anthem".into());
            }
            StaticDef::MayPlayFrom { .. } => {
                out.insert("card_advantage:play_from".into());
            }
            StaticDef::CantBlockBy { .. } | StaticDef::Restrict { .. } => {
                out.insert("combat_restriction".into());
            }
            _ => {}
        }
    }
    if f.saga_chapters > 0 {
        out.insert("saga".into());
    }
    for (k, name) in [
        (mtg_engine::behavior::Keyword::Flying, "evasion:flying"),
        (mtg_engine::behavior::Keyword::Trample, "evasion:trample"),
        (mtg_engine::behavior::Keyword::Menace, "evasion:menace"),
        (
            mtg_engine::behavior::Keyword::CantBeBlocked,
            "evasion:unblockable",
        ),
        (mtg_engine::behavior::Keyword::Shadow, "evasion:shadow"),
        (mtg_engine::behavior::Keyword::Fear, "evasion:fear"),
        (mtg_engine::behavior::Keyword::Infect, "infect"),
        (mtg_engine::behavior::Keyword::Exalted, "exalted"),
    ] {
        if f.keywords.has(k) {
            out.insert(name.into());
        }
    }
}

/// Conditional tags for playing card `idx` now (prefix `now:`), from the decider's view.
pub fn situational_tags(
    view: &InfoSetView,
    defs: &[CardDef],
    idx: u32,
    tags: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let me = view.me;
    let d = &defs[idx as usize];
    let f = d.front();
    let is = |o: &mtg_engine::view::ObjectView, ct: CardType| {
        defs[o.def as usize].front().type_line.has(ct)
    };
    let mine: Vec<_> = view
        .battlefield
        .iter()
        .filter(|o| o.controller == me)
        .collect();
    let theirs: Vec<_> = view
        .battlefield
        .iter()
        .filter(|o| o.controller != me)
        .collect();
    let my_creatures = mine.iter().filter(|o| is(o, CardType::Creature)).count() as i32;
    let opp_creatures = theirs.iter().filter(|o| is(o, CardType::Creature)).count() as i32;
    let my_power: i32 = mine
        .iter()
        .filter(|o| is(o, CardType::Creature))
        .map(|o| o.power.max(0))
        .sum();
    let opp_max_power = theirs
        .iter()
        .filter(|o| is(o, CardType::Creature))
        .map(|o| o.power)
        .max()
        .unwrap_or(0);
    let min_opp_life = view
        .players
        .iter()
        .filter(|p| p.id != me && !p.lost)
        .map(|p| p.life)
        .min()
        .unwrap_or(40);
    let has = |t: &str| tags.contains(t);
    // Removal: is there something worth removing? (Only for removal spells.)
    if has("removal") && f.spell.is_some() {
        let target_types: Vec<CardType> = [
            ("removal:creature", CardType::Creature),
            ("removal:artifact", CardType::Artifact),
            ("removal:enchantment", CardType::Enchantment),
            ("removal:planeswalker", CardType::Planeswalker),
            ("removal:land", CardType::Land),
        ]
        .iter()
        .filter(|(t, _)| has(t))
        .map(|x| x.1)
        .collect();
        let any_target = if target_types.is_empty() {
            !theirs.is_empty()
        } else {
            theirs
                .iter()
                .any(|o| target_types.iter().any(|t| is(o, *t)))
        };
        if !any_target && !has("burn:face") {
            out.insert("now:no_target".into());
        } else if has("removal:creature") && opp_max_power >= 4 {
            out.insert("now:big_target".into());
        }
    }
    // Sweepers: who loses more?
    if has("sweeper") {
        let diff = opp_creatures - my_creatures;
        out.insert(
            if diff >= 2 {
                "now:sweeper_favorable"
            } else if diff <= -1 {
                "now:sweeper_unfavorable"
            } else {
                "now:sweeper_even"
            }
            .into(),
        );
    }
    // Lethal checks.
    let burn = [
        ("burn:1", 1),
        ("burn:2", 2),
        ("burn:3", 3),
        ("burn:4-5", 4),
        ("burn:6+", 6),
    ]
    .iter()
    .filter(|(t, _)| has(t))
    .map(|x| x.1)
    .max()
    .unwrap_or(0);
    if has("burn:face") && burn > 0 && burn >= min_opp_life {
        out.insert("now:lethal".into());
    }
    if has("team_pump")
        && my_creatures >= 2
        && my_power + my_creatures * 2 >= min_opp_life
        && view.active == me
    {
        out.insert("now:lethal_pump".into());
    }
    // Anthems and token makers: board width.
    if has("anthem") || has("team_pump") {
        out.insert(
            if my_creatures >= 3 {
                "now:wide_board"
            } else {
                "now:narrow_board"
            }
            .into(),
        );
    }
    // Payoffs with fuel.
    let hand_count = |pred: &dyn Fn(&CardDef) -> bool| {
        view.my_hand
            .iter()
            .filter(|o| pred(&defs[o.def as usize]))
            .count()
    };
    if has("payoff:cast:instant_sorcery")
        && hand_count(&|x| {
            x.front().type_line.has(CardType::Instant) || x.front().type_line.has(CardType::Sorcery)
        }) >= 2
    {
        out.insert("now:payoff_fuel".into());
    }
    if has("payoff:landfall") && hand_count(&|x| x.front().type_line.has(CardType::Land)) >= 1 {
        out.insert("now:payoff_fuel".into());
    }
    if has("payoff:enters:creature")
        && hand_count(&|x| x.front().type_line.has(CardType::Creature)) >= 2
    {
        out.insert("now:payoff_fuel".into());
    }
    // Reanimation needs a target.
    if has("reanimation") || has("recursion") {
        let gy = view
            .graveyards
            .get(me as usize)
            .map(|g| g.len())
            .unwrap_or(0);
        out.insert(
            if gy == 0 {
                "now:empty_graveyard"
            } else {
                "now:graveyard_fuel"
            }
            .into(),
        );
    }
    // Ramp without lands in hand still ramps; ramp that puts lands from hand needs one.
    if has("ramp:land") && hand_count(&|x| x.front().type_line.has(CardType::Land)) == 0 {
        out.insert("now:no_land_in_hand".into());
    }
    // Draw: hand state.
    if has("draw") {
        out.insert(
            if view.my_hand.len() <= 2 {
                "now:hand_low"
            } else if view.my_hand.len() >= 7 {
                "now:hand_full"
            } else {
                "now:hand_ok"
            }
            .into(),
        );
    }
    // Sacrifice outlets need fodder.
    if has("sac_outlet") {
        let tokens = mine
            .iter()
            .filter(|o| defs[o.def as usize].is_token)
            .count();
        out.insert(
            if tokens > 0 {
                "now:sac_fodder"
            } else {
                "now:no_fodder"
            }
            .into(),
        );
    }
    // Equipment and auras need a creature.
    if (has("equip") || f.type_line.has_sub("Aura")) && my_creatures == 0 {
        out.insert("now:no_creature_to_carry".into());
    }
    out
}
