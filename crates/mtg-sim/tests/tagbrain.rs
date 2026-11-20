//! Tag brain: tag derivation, Forge hint parsing, rule evaluation and the shipped knowledge base.
use mtg_engine::testkit::card;
use mtg_sim::tagbrain::{play_tags, score, KnowledgeBase};
use std::collections::BTreeMap;

#[test]
fn knowledge_base_is_well_formed() {
    let kb = KnowledgeBase::load_default();
    assert!(kb.rules.len() >= 100, "{} rules", kb.rules.len());
    let mut ids = std::collections::BTreeSet::new();
    for r in &kb.rules {
        assert!(ids.insert(r.id.clone()), "duplicate rule id {}", r.id);
        assert!(!r.why.is_empty(), "rule {} has no reason", r.id);
        for a in &r.applies {
            assert!(
                ["cast", "activate", "land"].contains(&a.as_str()),
                "rule {} applies to {a}",
                r.id
            );
        }
    }
}

#[test]
fn tags_from_script_text_and_forge_hints() {
    let ramp =
        mtg_engine::behavior::compile(&card("Rock", "{2}", "Artifact", "{T}: Add {C}{C}.", None));
    let t = play_tags(&ramp);
    assert!(
        t.contains("ramp") && t.contains("type:artifact") && t.contains("fidelity:exact"),
        "{t:?}"
    );
    let stub = mtg_engine::behavior::compile(&card(
        "Mystery",
        "{3}{B}",
        "Creature — Horror",
        "Whenever another creature you control dies, each opponent loses 1 life and you scry 1.",
        Some(("2", "2")),
    ));
    let t = play_tags(&stub);
    assert!(
        t.contains("fidelity:stub") && t.contains("death_payoff") && t.contains("drain"),
        "text sniffing: {t:?}"
    );
    let hints = mtg_sim::scripts::forge_hint_tags("Name:X\nDeckHas:Ability$Token & Ability$Sacrifice\nDeckHints:Type$Artifact\nSVar:PlayMain1:TRUE\nSVar:SacMe:3\nSVar:BuffedBy:Artifact");
    for h in [
        "forge:has:token",
        "forge:has:sacrifice",
        "forge:hints:type:artifact",
        "forge:ai:play_main1",
        "forge:ai:sac_me:3",
        "forge:ai:buffed_by:artifact",
    ] {
        assert!(hints.contains(&h.to_string()), "{h} missing from {hints:?}");
    }
}

#[test]
fn rules_respond_to_state() {
    let kb = KnowledgeBase::load_default();
    let sweeper = mtg_engine::behavior::compile(&card(
        "Wrath",
        "{2}{W}{W}",
        "Sorcery",
        "Destroy all creatures.",
        None,
    ));
    let tags = play_tags(&sweeper);
    let mut f: BTreeMap<String, f64> = BTreeMap::new();
    f.insert("turn".into(), 6.0);
    f.insert("my_creatures".into(), 0.0);
    f.insert("opp_creatures_total".into(), 6.0);
    f.insert("board_diff".into(), -8.0);
    let behind = score(&kb, "cast", &tags, &f, &BTreeMap::new(), &BTreeMap::new());
    f.insert("board_diff".into(), 3.0);
    f.insert("my_creatures".into(), 4.0);
    let ahead = score(&kb, "cast", &tags, &f, &BTreeMap::new(), &BTreeMap::new());
    assert!(behind.score > 5.0, "sweep when behind: {:?}", behind.fired);
    assert!(
        ahead.score < -10.0,
        "never sweep while ahead: {:?}",
        ahead.fired
    );
    let anthem = mtg_engine::behavior::compile(&card(
        "Banner",
        "{3}",
        "Artifact",
        "Creatures you control get +1/+1.",
        None,
    ));
    let at = play_tags(&anthem);
    let mut g: BTreeMap<String, f64> = BTreeMap::new();
    g.insert("my_creatures".into(), 0.0);
    let empty = score(&kb, "cast", &at, &g, &BTreeMap::new(), &BTreeMap::new()).score;
    g.insert("my_creatures".into(), 6.0);
    let wide = score(&kb, "cast", &at, &g, &BTreeMap::new(), &BTreeMap::new()).score;
    assert!(
        wide > empty + 5.0,
        "anthem scales with board: {empty} vs {wide}"
    );
}

/// Pilot benchmark positions: the pilot with the tag brain must pass all of them, and the tag
/// brain must not make any position worse than the primary pilot alone.
#[test]
fn pilot_benchmarks() {
    let on = mtg_sim::bench::run(true);
    let off = mtg_sim::bench::run(false);
    for (a, b) in on.iter().zip(off.iter()) {
        assert!(
            a.passed || !b.passed,
            "tag brain regressed {}: chose {}",
            a.id,
            a.chose
        );
    }
    let failed: Vec<_> = on
        .iter()
        .filter(|x| !x.passed)
        .map(|x| format!("{}: chose {}", x.id, x.chose))
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}
