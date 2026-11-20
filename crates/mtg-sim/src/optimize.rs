//! Deck optimizer v1 (spec 11): candidate swaps by role tags and color identity, cheap paired
//! screening, validation on hold-out seeds in goldfish and a disruption scenario, greedy
//! combination, explanations and confidence labels.
//!
//! Guard against fidelity artifacts: only cards simulated exactly (tier A or B) are cut or added.
//! A stubbed card looks useless in simulation because its abilities are inert, so judging it
//! would be judging the simulator.
use crate::compare::{compare, PairedMetric};
use crate::manifest::Manifest;
use mtg_cards::{Card, CardDb, Deck, DeckEntry};
use mtg_engine::behavior::Tier;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Constraints {
    pub max_swaps: usize,
    /// Card names never cut (the commander is always kept).
    pub must_keep: Vec<String>,
    /// Do not touch lands (mana base lock).
    pub lock_mana_base: bool,
    /// Highest Commander Bracket allowed; Game Changers are only added at bracket 4+.
    pub bracket: u8,
    pub cuts_considered: usize,
    pub adds_per_cut: usize,
    pub screen_games: usize,
    pub validate_games: usize,
    pub disruption_preset: String,
}

impl Default for Constraints {
    fn default() -> Self {
        Constraints {
            max_swaps: 3,
            must_keep: vec![],
            lock_mana_base: true,
            bracket: 3,
            cuts_considered: 6,
            adds_per_cut: 8,
            screen_games: 200,
            validate_games: 800,
            disruption_preset: "mid".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Suggestion {
    pub swap_out: Vec<String>,
    pub swap_in: Vec<String>,
    /// Paired differences (B − A) on hold-out seeds.
    pub delta_goldfish: Vec<PairedMetric>,
    pub delta_disruption: Vec<PairedMetric>,
    pub scenarios_tested: Vec<String>,
    pub mechanism: String,
    pub risks: Vec<String>,
    /// strong | suggestive | noise
    pub confidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizeReport {
    pub deck: String,
    pub constraints: Constraints,
    pub baseline_median_kill: f64,
    pub cuts_considered: Vec<(String, String)>,
    pub screened: usize,
    pub suggestions: Vec<Suggestion>,
    pub combined: Option<Suggestion>,
    pub notes: Vec<String>,
}

fn with_swap(deck: &Deck, out: &str, inn: &Card) -> Deck {
    let mut d = deck.clone();
    if let Some(e) = d.mainboard.iter_mut().find(|e| e.name == out) {
        if e.qty > 1 {
            e.qty -= 1;
        } else {
            d.mainboard.retain(|e| e.name != out);
        }
    }
    d.mainboard.push(DeckEntry {
        name: inn.name.clone(),
        oracle_id: inn.oracle_id.clone(),
        qty: 1,
        tags: vec![],
    });
    d.name = format!("{} (-{} +{})", deck.name, out, inn.name);
    d.id = d.content_id();
    d
}

fn manifest_for(
    db: &CardDb,
    base: &Manifest,
    deck: Deck,
    seed: u64,
    games: usize,
) -> anyhow::Result<Manifest> {
    let mut table = crate::decks::DefTable::with_forge(
        crate::scripts::default_forge().filter(|_| base.script_set.contains("forge")),
    );
    let l = crate::decks::load_deck(db, &deck, &mut table, base.policy)?;
    let mut m = base.clone();
    m.plan = crate::plan::generate(&deck.id, &deck.name, &table.defs, &l.commanders, &l.library);
    m.deck = deck;
    m.master_seed = seed;
    m.games = games;
    Ok(m)
}

fn kill(ms: &[PairedMetric]) -> &PairedMetric {
    &ms[0]
}

fn mechanism(ms: &[PairedMetric]) -> String {
    let mut parts = vec![];
    for m in ms.iter().skip(1) {
        if m.label == "noise" {
            continue;
        }
        let what = match m.metric.as_str() {
            "kill_by_turn_10" => format!("kill-by-turn-10 rate {:+.1} points", 100.0 * m.diff),
            "first_elimination_turn" => format!("first elimination {:+.2} turns", m.diff),
            "commander_cast_turn" => format!("commander cast {:+.2} turns", m.diff),
            "mana_screw" => format!("mana screw {:+.1} points", 100.0 * m.diff),
            "damage_by_turn_8" => format!("damage by turn 8 {:+.1}", m.diff),
            other => format!("{other} {:+.2}", m.diff),
        };
        parts.push(what);
    }
    if parts.is_empty() {
        "no secondary metric changed detectably".into()
    } else {
        parts.join("; ")
    }
}

/// Run the optimizer on a baseline manifest (goldfish scenario).
pub fn optimize(db: &CardDb, base: &Manifest, c: &Constraints) -> anyhow::Result<OptimizeReport> {
    let mut notes = vec![];
    let forge = crate::scripts::default_forge().filter(|_| base.script_set.contains("forge"));
    let best = |card: &Card| crate::scripts::best_def(card, forge.as_deref()).0;
    // Baseline run (its own seed) for cut selection.
    let mut b = base.clone();
    b.games = c.screen_games.max(300);
    let baseline = crate::manifest::run(db, &b, &[], None)?;
    let cmd_names: BTreeSet<String> = base
        .deck
        .commanders
        .iter()
        .map(|e| e.name.clone())
        .collect();
    let mut cuts: Vec<(f64, String, String)> = vec![];
    let mut protected_interaction = vec![];
    for e in &base.deck.mainboard {
        let Some(card) = db.by_oracle_id(&e.oracle_id) else {
            continue;
        };
        if cmd_names.contains(&e.name)
            || c.must_keep.contains(&e.name)
            || (c.lock_mana_base && card.is_land())
            || card.is_basic_land()
        {
            continue;
        }
        let d = best(&card);
        if d.tier > Tier::B {
            continue; // cannot judge a stub
        }
        // Interaction has nothing to act on against goldfish or scripted opponents, so no
        // available scenario can measure its value. Never cut it on simulation evidence.
        let interaction = d.tags.iter().any(|t| {
            matches!(
                t.as_str(),
                "removal" | "counterspell" | "sweeper" | "protection" | "graveyard_hate"
            )
        }) || d.faces.iter().any(|f| {
            f.spell
                .as_ref()
                .map(|sp| {
                    sp.targets
                        .iter()
                        .chain(sp.modes.iter().flat_map(|m| m.0.iter()))
                        .any(|t| {
                            t.kind == mtg_engine::script::TargetKind::Spell
                                || t.filter.controller == Some(mtg_engine::script::Who::Opponents)
                        })
                })
                .unwrap_or(false)
        });
        if interaction {
            protected_interaction.push(e.name.clone());
            continue;
        }
        let perf = baseline.results.cards.iter().find(|p| p.name == e.name);
        let (dead, cast, turn) = perf
            .map(|p| {
                (
                    p.dead_rate.unwrap_or(0.0),
                    p.cast_rate,
                    p.mean_cast_turn.unwrap_or(20.0),
                )
            })
            .unwrap_or((0.0, 0.0, 20.0));
        // Higher = weaker: dead in hand, rarely cast, cast late.
        let weakness = dead * 2.0 + (1.0 - cast) + turn / 20.0;
        let reason = format!(
            "dead {:.0}%, cast {:.0}%, mean cast turn {:.1}",
            100.0 * dead,
            100.0 * cast,
            turn
        );
        cuts.push((weakness, e.name.clone(), reason));
    }
    cuts.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then(a.1.cmp(&b.1)));
    cuts.truncate(c.cuts_considered);
    let in_deck: BTreeSet<String> = base
        .deck
        .mainboard
        .iter()
        .chain(base.deck.commanders.iter())
        .map(|e| e.oracle_id.clone())
        .collect();
    let ci = base
        .deck
        .commanders
        .iter()
        .filter_map(|e| db.by_oracle_id(&e.oracle_id))
        .fold(mtg_cards::Colors::NONE, |a, c| a.union(c.color_identity));
    let role_tags = [
        "ramp",
        "land_ramp",
        "draw",
        "tutor",
        "removal",
        "token_maker",
        "cost_reducer",
        "win_con_candidate",
        "mana_rock",
        "mana_dork",
        "protection",
        "recursion",
    ];
    // Screening.
    let mut screened: Vec<(f64, String, Arc<Card>, Vec<PairedMetric>)> = vec![];
    let mut n_screened = 0;
    for (_, out, _) in &cuts {
        let out_card = db.get(out).unwrap();
        let out_tags: BTreeSet<&str> = mtg_cards::tags::derive_tags(&out_card)
            .into_iter()
            .filter(|t| role_tags.contains(t))
            .collect();
        let out_land = out_card.is_land();
        let mut cands: Vec<Arc<Card>> = db
            .cards()
            .iter()
            .filter(|x| {
                x.commander_legality == mtg_cards::model::Legality::Legal
                    && x.color_identity.is_subset_of(ci)
                    && !in_deck.contains(&x.oracle_id)
                    && x.edhrec_rank.is_some()
                    && (c.bracket >= 4 || !x.game_changer)
                    && x.is_land() == out_land
            })
            .filter(|x| {
                let t = mtg_cards::tags::derive_tags(x);
                out_tags.is_empty() || out_tags.iter().any(|ot| t.contains(ot))
            })
            .cloned()
            .collect();
        cands.sort_by_key(|x| (x.edhrec_rank.unwrap(), x.name.clone()));
        let mut picked = 0;
        for cand in cands {
            if picked >= c.adds_per_cut {
                break;
            }
            if best(&cand).tier > Tier::A {
                continue; // only add exactly simulated cards
            }
            picked += 1;
            let variant = with_swap(&base.deck, out, &cand);
            let ma = manifest_for(
                db,
                base,
                base.deck.clone(),
                base.master_seed + 1,
                c.screen_games,
            )?;
            let mb = manifest_for(db, base, variant, base.master_seed + 1, c.screen_games)?;
            let (cmp, _, _) = compare(db, &ma, &mb, true, c.screen_games, c.screen_games, None)?;
            n_screened += 1;
            screened.push((
                kill(&cmp.metrics).diff,
                out.clone(),
                cand.clone(),
                cmp.metrics,
            ));
        }
    }
    screened.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap()
            .then(a.1.cmp(&b.1))
            .then(a.2.name.cmp(&b.2.name))
    });
    // Validation on hold-out seeds (different master seed than screening), goldfish + disruption.
    let holdout_seed = base.master_seed + 1_000_003;
    let (model, _) = crate::opponents::preset(&c.disruption_preset)?;
    let mut suggestions = vec![];
    let mut used_out: BTreeSet<String> = BTreeSet::new();
    for (diff, out, inn, _) in screened.iter().filter(|s| s.0 < 0.0).take(c.max_swaps * 2) {
        if used_out.contains(out) {
            continue;
        }
        let _ = diff;
        let variant = with_swap(&base.deck, out, inn);
        let ma = manifest_for(db, base, base.deck.clone(), holdout_seed, c.validate_games)?;
        let mb = manifest_for(db, base, variant.clone(), holdout_seed, c.validate_games)?;
        let (g, _, _) = compare(db, &ma, &mb, true, c.validate_games, c.validate_games, None)?;
        let (mut da, mut dbm) = (ma.clone(), mb.clone());
        da.scenario.disruption = Some(model.clone());
        dbm.scenario.disruption = Some(model.clone());
        let (dz, _, _) = compare(
            db,
            &da,
            &dbm,
            true,
            c.validate_games,
            c.validate_games,
            None,
        )?;
        let gk = kill(&g.metrics);
        let dk = kill(&dz.metrics);
        let confidence = if gk.ci_high < 0.0 && gk.diff.abs() >= gk.meaningful && dk.diff <= 0.0 {
            "strong"
        } else if gk.ci_high < 0.0 {
            "suggestive"
        } else {
            "noise"
        };
        let mut risks = vec![];
        if dk.ci_low > 0.0 {
            risks.push(format!(
                "slower against the '{}' disruption preset ({:+.2} turns)",
                c.disruption_preset, dk.diff
            ));
        } else if dk.label == "noise" {
            risks.push(format!(
                "no detectable effect against the '{}' disruption preset",
                c.disruption_preset
            ));
        }
        let ind = best(inn);
        if ind.tier == Tier::B {
            risks.push(format!(
                "{} is approximated: {}",
                inn.name,
                ind.notes.join("; ")
            ));
        }
        risks.push(
            "goldfish and scripted opponents only: no politics, blockers or table-specific removal"
                .into(),
        );
        if confidence != "noise" {
            used_out.insert(out.clone());
        }
        suggestions.push(Suggestion {
            swap_out: vec![out.clone()],
            swap_in: vec![inn.name.clone()],
            mechanism: format!(
                "kill turn {:+.2} (95% CI {:+.2} to {:+.2}) on hold-out seeds; {}",
                gk.diff,
                gk.ci_low,
                gk.ci_high,
                mechanism(&g.metrics)
            ),
            delta_goldfish: g.metrics,
            delta_disruption: dz.metrics,
            scenarios_tested: vec![
                "goldfish (hold-out seeds)".into(),
                format!("pod-scripted:{} (hold-out seeds)", c.disruption_preset),
            ],
            risks,
            confidence: confidence.into(),
        });
    }
    suggestions.sort_by(|a, b| {
        let r = |s: &str| match s {
            "strong" => 0,
            "suggestive" => 1,
            _ => 2,
        };
        r(&a.confidence).cmp(&r(&b.confidence)).then(
            kill(&a.delta_goldfish)
                .diff
                .partial_cmp(&kill(&b.delta_goldfish).diff)
                .unwrap(),
        )
    });
    // Greedy combination of non-noise swaps, re-validated together on another hold-out seed set.
    let mut chosen: Vec<&Suggestion> = vec![];
    for sg in suggestions.iter().filter(|s| s.confidence != "noise") {
        if chosen.len() >= c.max_swaps {
            break;
        }
        // Singleton: each added card at most once, each cut at most once.
        if chosen
            .iter()
            .any(|x| x.swap_in[0] == sg.swap_in[0] || x.swap_out[0] == sg.swap_out[0])
        {
            continue;
        }
        chosen.push(sg);
    }
    let combined = if chosen.len() >= 2 {
        let mut d = base.deck.clone();
        for s in &chosen {
            let inn = db.get(&s.swap_in[0]).unwrap();
            d = with_swap(&d, &s.swap_out[0], &inn);
        }
        let v = mtg_cards::validate::validate(db, &d);
        if !v.legal {
            anyhow::bail!("internal error: combined deck is not legal: {:?}", v.issues);
        }
        let seed2 = base.master_seed + 2_000_003;
        let ma = manifest_for(db, base, base.deck.clone(), seed2, c.validate_games)?;
        let mb = manifest_for(db, base, d, seed2, c.validate_games)?;
        let (g, _, _) = compare(db, &ma, &mb, true, c.validate_games, c.validate_games, None)?;
        let (mut da, mut dbm) = (ma.clone(), mb.clone());
        da.scenario.disruption = Some(model.clone());
        dbm.scenario.disruption = Some(model);
        let (dz, _, _) = compare(
            db,
            &da,
            &dbm,
            true,
            c.validate_games,
            c.validate_games,
            None,
        )?;
        let gk = kill(&g.metrics);
        Some(Suggestion {
            swap_out: chosen.iter().map(|s| s.swap_out[0].clone()).collect(),
            swap_in: chosen.iter().map(|s| s.swap_in[0].clone()).collect(),
            mechanism: format!("all swaps together: kill turn {:+.2} (95% CI {:+.2} to {:+.2}) on a second hold-out seed set; {}", gk.diff, gk.ci_low, gk.ci_high, mechanism(&g.metrics)),
            confidence: (if gk.ci_high < 0.0 && gk.diff.abs() >= gk.meaningful { "strong" } else if gk.ci_high < 0.0 { "suggestive" } else { "noise" }).into(),
            delta_goldfish: g.metrics,
            delta_disruption: dz.metrics,
            scenarios_tested: vec!["goldfish (hold-out seeds 2)".into(), format!("pod-scripted:{} (hold-out seeds 2)", c.disruption_preset)],
            risks: vec!["swaps can interact; the combined result is what counts".into()],
        })
    } else {
        None
    };
    if !protected_interaction.is_empty() {
        notes.push(format!("Not considered for cuts because goldfish and scripted opponents give them nothing to act on, so their value cannot be measured here: {}.", protected_interaction.join(", ")));
    }
    notes.push("Cuts and additions are limited to cards simulated exactly (tier A, or B for cuts); stubbed cards are never judged.".into());
    notes.push(format!("Screening used {} paired games per swap on seed {}; validation used {} games on separate hold-out seeds, so screening luck does not carry over.", c.screen_games, base.master_seed + 1, c.validate_games));
    Ok(OptimizeReport {
        deck: base.deck.name.clone(),
        constraints: c.clone(),
        baseline_median_kill: baseline.results.median_kill_turn.value,
        cuts_considered: cuts.into_iter().map(|(_, n, r)| (n, r)).collect(),
        screened: n_screened,
        suggestions,
        combined,
        notes,
    })
}

impl OptimizeReport {
    pub fn to_markdown(&self) -> String {
        let mut s = format!("# Optimizer: {}\n\nBaseline median kill turn {:.1}. Screened {} swaps; validated the best on hold-out seeds.\n\n", self.deck, self.baseline_median_kill, self.screened);
        s.push_str("## Suggestions\n\n| Confidence | Out | In | Kill turn, goldfish (B − A, 95% CI) | Kill turn vs disruption | Mechanism |\n|---|---|---|---:|---:|---|\n");
        for x in &self.suggestions {
            let g = &x.delta_goldfish[0];
            let d = &x.delta_disruption[0];
            s.push_str(&format!(
                "| {} | {} | {} | {:+.2} ({:+.2} to {:+.2}) | {:+.2} ({:+.2} to {:+.2}) | {} |\n",
                x.confidence,
                x.swap_out.join(", "),
                x.swap_in.join(", "),
                g.diff,
                g.ci_low,
                g.ci_high,
                d.diff,
                d.ci_low,
                d.ci_high,
                x.mechanism
            ));
        }
        if let Some(cb) = &self.combined {
            s.push_str(&format!(
                "\n**Combined ({}):** -{} +{}. {}\n",
                cb.confidence,
                cb.swap_out.join(", -"),
                cb.swap_in.join(", +"),
                cb.mechanism
            ));
        }
        s.push_str("\nNegative kill-turn differences are faster (better). Confidence: strong = faster on hold-out seeds by at least 0.25 turns with the interval excluding 0, and not slower against disruption; suggestive = faster on hold-out seeds but smaller or not confirmed against disruption; noise = not distinguishable from no change.\n\n## Cuts considered\n\n");
        for (n, r) in &self.cuts_considered {
            s.push_str(&format!("- {n}: {r}\n"));
        }
        s.push_str("\n## Risks and limits\n\n");
        for x in self.suggestions.iter().filter(|x| x.confidence != "noise") {
            s.push_str(&format!(
                "- {} → {}: {}\n",
                x.swap_out[0],
                x.swap_in[0],
                x.risks.join("; ")
            ));
        }
        for n in &self.notes {
            s.push_str(&format!("- {n}\n"));
        }
        s.push_str("- The simulator cannot see politics, table-specific removal, or how the deck feels to play.\n");
        s
    }
}
