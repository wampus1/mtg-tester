//! Card tagging v1: derive role tags from oracle text, types and produced mana.
//! Tags drive pilot heuristics, analytics grouping and optimizer candidate generation.
//! They are heuristics (marked by `TAGGER_VERSION`) and can be overridden per card.
use crate::model::Card;
use crate::typeline::CardType;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const TAGGER_VERSION: &str = "tags-v1";

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: Lazy<Regex> = Lazy::new(|| Regex::new($pat).unwrap());
    };
}

re!(
    ADD_MANA,
    r"\badd \{|\badd (one|two|three|x) mana|\badd an amount of"
);
re!(TAP_ADD, r"\{t\}(, [^:]+)?: add ");
re!(
    LAND_TO_BF,
    r"search your library for (up to \w+ |a |an )?[^.]*\b(land|forest|island|swamp|mountain|plains|gate)s?\b[^.]*cards?[^.]*onto the battlefield|put (a|up to \w+) lands? cards? from your hand onto the battlefield|play an additional land|you may play (two|three|any number of) additional lands"
);
re!(
    DRAW,
    r"\bdraws? (a|an|one|two|three|four|five|six|seven|x|that many|\w+) cards?\b|\bdraw cards equal"
);
re!(
    TUTOR,
    r"search your library for (a|an|up to \w+|any number of)? ?[^.]*?\bcards?\b"
);
re!(
    TUTOR_LAND_ONLY,
    r"search your library for (a|an|up to \w+|any number of)? ?(basic |snow |nonbasic )?(land|forest|island|swamp|mountain|plains|gate|desert)s?( cards?)?( or (forest|island|swamp|mountain|plains))*( cards?)?[, ]"
);
re!(
    REMOVAL,
    r"(destroy|exile) (target|another target|up to (one|two|three) target)|deals? (\d+|x|that much) damage to (any target|target creature|target planeswalker|target permanent|each of up to)|target (creature|permanent) gets -\d+/-\d+|target (creature|artifact|enchantment|permanent|nonland permanent) (an opponent controls )?(to its owner's hand)|return target (nonland |creature |artifact |enchantment )?permanent to its owner's hand|target (player|opponent) sacrifices|fights? target"
);
re!(
    SWEEPER,
    r"(destroy|exile) all (creatures|nonland permanents|artifacts|enchantments|permanents|other creatures|nontoken)|deals? (\d+|x) damage to each creature|all creatures get -|each player sacrifices (all|a creature)|return all (creatures|nonland permanents)"
);
re!(COUNTER, r"\bcounter target\b");
re!(
    PROTECTION,
    r"(gains?|have|has) (hexproof|indestructible|shroud|protection from)|phases? out|can't be countered|you have hexproof"
);
re!(
    RECURSION,
    r"return (target |up to \w+ target |a |an |all )?[^.]*cards? from (your|a) graveyard to (your hand|the battlefield)|return ~ from your graveyard|cast [^.]* from your graveyard"
);
re!(
    REANIMATE,
    r"from (a|your|an opponent's) graveyards? onto the battlefield|return [^.]*creature cards? [^.]*graveyard to the battlefield"
);
re!(
    SAC_OUTLET,
    r"(^|\n|, )sacrifice (an?|another|x|one or more) [^:.]*:"
);
re!(
    TOKEN,
    r"\bcreates? (a|an|one|two|three|four|five|x|that many|\w+) [^.]*tokens?"
);
re!(
    ETB,
    r"when(ever)? (~|this (creature|artifact|enchantment|land|permanent)) enters"
);
re!(
    GY_HATE,
    r"exile (target player's|each opponent's|all|target card from a) graveyards?|exile all cards from (all )?graveyards|cards in graveyards can't|if a card would be put into an opponent's graveyard"
);
re!(
    WIN_ALT,
    r"you win the game|loses the game|each opponent loses (\d+|x|that much) life|deals? (\d+|x) damage to each opponent"
);
re!(
    STAX,
    r"(players|opponents|each player|your opponents) can't|(spells|abilities) (your opponents cast )?cost \{\d\} more|don't untap|doesn't untap|can't untap|skips? (their|his or her) untap"
);
re!(
    COST_REDUCER,
    r"(spells?|abilities) [^.]*cost \{\d\} less|costs? \{\d\} less to (cast|activate)|affinity for|convoke|improvise"
);
re!(UNTAPPER, r"\buntap (target|all|another|up to|each)");
re!(EXTRA_TURN, r"take an extra turn");
re!(
    MLD,
    r"destroy all lands|each player sacrifices [^.]*lands|destroy (all|each) (nonbasic )?lands?"
);
re!(ARTIFACT_SYN, r"\bartifacts?\b");
re!(
    DESIGNATION,
    r"become the monarch|take the initiative|venture into the dungeon"
);
re!(MANA_SYMBOLS_ADDED, r"add ((\{[wubrgc]\})+)");

fn text_of(card: &Card) -> String {
    let mut t = String::new();
    for f in &card.faces {
        let ft = f.oracle_text.replace(&f.name, "~");
        let ft = ft.replace(&card.name, "~");
        t.push_str(&ft.to_lowercase());
        t.push('\n');
    }
    t
}

/// Derive tags for a card. Deterministic; order of output is sorted.
pub fn derive_tags(card: &Card) -> BTreeSet<&'static str> {
    let mut tags = BTreeSet::new();
    let t = text_of(card);
    let tl = card.type_line();
    let is = |ct| tl.has(ct);
    let land = is(CardType::Land);
    let creature = is(CardType::Creature);
    let artifact = is(CardType::Artifact);
    let instant_sorc = is(CardType::Instant) || is(CardType::Sorcery);
    if land {
        tags.insert("land");
        if card.is_basic_land() {
            tags.insert("basic_land");
        }
        let colors = card
            .produced_mana
            .iter()
            .filter(|m| m.as_str() != "C")
            .count();
        if colors >= 2 || t.contains("any color") {
            tags.insert("mana_fixing");
        }
        if t.contains("enters tapped") || t.contains("enters the battlefield tapped") {
            tags.insert("etb_tapped");
        }
    }
    let produces = !card.produced_mana.is_empty() || ADD_MANA.is_match(&t);
    if !land && produces && TAP_ADD.is_match(&t) {
        if creature {
            tags.insert("mana_dork");
        } else if artifact {
            tags.insert("mana_rock");
        } else {
            tags.insert("mana_source");
        }
        tags.insert("ramp");
    }
    if !land && instant_sorc && ADD_MANA.is_match(&t) {
        tags.insert("ritual");
    }
    if LAND_TO_BF.is_match(&t) && !land {
        tags.insert("land_ramp");
        tags.insert("ramp");
    }
    // Fast mana: produces more mana than it costs, cheaply.
    if (tags.contains("mana_rock") || tags.contains("ritual") || tags.contains("mana_source"))
        && card.mana_value <= 2.0
    {
        let max_added = MANA_SYMBOLS_ADDED
            .captures_iter(&t)
            .map(|c| c[1].matches('{').count())
            .max()
            .unwrap_or(1) as f32;
        if max_added > card.mana_value || card.mana_value == 0.0 {
            tags.insert("fast_mana");
        }
    }
    if DRAW.is_match(&t) {
        tags.insert("draw");
    }
    if TUTOR.is_match(&t) && !TUTOR_LAND_ONLY.is_match(&t) {
        tags.insert("tutor");
    } else if TUTOR.is_match(&t) {
        tags.insert("land_tutor");
    }
    if REMOVAL.is_match(&t) {
        tags.insert("removal");
    }
    if SWEEPER.is_match(&t) {
        tags.insert("sweeper");
    }
    if COUNTER.is_match(&t) {
        tags.insert("counterspell");
    }
    if PROTECTION.is_match(&t) {
        tags.insert("protection");
    }
    if RECURSION.is_match(&t) {
        tags.insert("recursion");
    }
    if REANIMATE.is_match(&t) {
        tags.insert("reanimation");
    }
    if SAC_OUTLET.is_match(&t) {
        tags.insert("sac_outlet");
    }
    if TOKEN.is_match(&t) {
        tags.insert("token_maker");
    }
    if ETB.is_match(&t) {
        tags.insert("etb_value");
    }
    if GY_HATE.is_match(&t) {
        tags.insert("graveyard_hate");
    }
    if WIN_ALT.is_match(&t) {
        tags.insert("win_con_candidate");
    }
    if creature {
        let p: i32 = card
            .front()
            .power
            .as_deref()
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        if p >= 6 || card.has_keyword("Infect") || card.has_keyword("Double strike") {
            tags.insert("win_con_candidate");
        }
    }
    if STAX.is_match(&t) {
        tags.insert("stax");
    }
    if COST_REDUCER.is_match(&t) && !instant_sorc {
        tags.insert("cost_reducer");
    }
    if UNTAPPER.is_match(&t) || t.contains("infinite") {
        tags.insert("combo_piece_candidate");
    }
    if EXTRA_TURN.is_match(&t) {
        tags.insert("extra_turn");
    }
    if MLD.is_match(&t) {
        tags.insert("mass_land_denial");
    }
    if ARTIFACT_SYN.is_match(&t) && !(artifact && t.trim().is_empty()) {
        tags.insert("artifact_synergy");
    }
    if DESIGNATION.is_match(&t) {
        tags.insert("designation");
    }
    if artifact {
        tags.insert("artifact");
    }
    if creature {
        tags.insert("creature");
    }
    tags
}

/// User tag overrides: per card name, tags to add and remove. Versioned with the deck.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TagOverrides {
    pub version: u32,
    #[serde(default)]
    pub add: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub remove: BTreeMap<String, Vec<String>>,
}

pub fn tags_with_overrides(
    card: &Card,
    user_tags: &[String],
    ov: Option<&TagOverrides>,
) -> Vec<String> {
    let mut set: BTreeSet<String> = derive_tags(card).into_iter().map(String::from).collect();
    for t in user_tags {
        set.insert(t.to_lowercase().replace(' ', "_"));
    }
    if let Some(ov) = ov {
        if let Some(a) = ov.add.get(&card.name) {
            set.extend(a.iter().cloned());
        }
        if let Some(r) = ov.remove.get(&card.name) {
            for t in r {
                set.remove(t);
            }
        }
    }
    set.into_iter().collect()
}
