//! Fidelity reports (spec 5.3) and the coverage dashboard (5.4).
use mtg_engine::behavior::{CardDef, LineStatus, Tier};
use mtg_engine::events::{Event, EventKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlaggedCard {
    pub name: String,
    pub tier: Tier,
    pub note: String,
    /// How likely the approximation changes conclusions: high / medium / low.
    pub sensitivity: String,
    /// Fraction of games in which the card was cast or played (if games were run).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_rate: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FidelityReport {
    pub compiler: String,
    pub cards: usize,
    pub percent_tier_a: f64,
    pub percent_tier_b: f64,
    pub percent_tier_c: f64,
    pub percent_tier_x: f64,
    /// Share of card plays (casts + land drops) by tier, if games were run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_weighted_by_tier: Option<BTreeMap<String, f64>>,
    pub flagged_cards: Vec<FlaggedCard>,
    /// Card count by script source (our parser, translated Forge script, manual override).
    #[serde(default)]
    pub by_source: BTreeMap<String, u32>,
    pub unresolved_removed: Vec<String>,
    /// Interactions between scripted objects not covered by tests (spec 5.5). Empty until
    /// card scripts with interacting effects exist.
    pub unvalidated_interactions: Vec<String>,
    pub policy: String,
    /// Engine that played the games ("ours" or "forge") and why.
    #[serde(default = "ours")]
    pub engine: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub engine_note: String,
}

fn ours() -> String {
    "ours".into()
}

fn sensitivity(d: &CardDef, is_commander: bool) -> &'static str {
    if is_commander {
        return "high";
    }
    let key = [
        "ramp",
        "draw",
        "tutor",
        "win_con_candidate",
        "combo_piece_candidate",
        "cost_reducer",
        "token_maker",
    ];
    if d.tags.iter().any(|t| key.contains(&t.as_str())) {
        "high"
    } else if d
        .tags
        .iter()
        .any(|t| t == "removal" || t == "counterspell" || t == "protection" || t == "recursion")
    {
        "medium"
    } else {
        "low"
    }
}

/// Build a fidelity report for a deck: `cards` lists (definition, copies, is_commander).
pub fn deck_report(
    cards: &[(&CardDef, u32, bool)],
    games: Option<&[Vec<Event>]>,
    removed: &[String],
    policy: &str,
) -> FidelityReport {
    let total: u32 = cards.iter().map(|c| c.1).sum();
    let mut by_tier = [0u32; 4];
    for (d, n, _) in cards {
        by_tier[d.tier as usize] += n;
    }
    let pct = |x: u32| {
        if total == 0 {
            0.0
        } else {
            100.0 * x as f64 / total as f64
        }
    };
    // Play counts per card name from events.
    let mut plays: BTreeMap<String, u32> = BTreeMap::new();
    let mut games_with: BTreeMap<String, u32> = BTreeMap::new();
    let mut n_games = 0;
    if let Some(gs) = games {
        n_games = gs.len();
        for g in gs {
            let mut seen = std::collections::BTreeSet::new();
            for e in g {
                let name = match &e.kind {
                    EventKind::SpellCast {
                        player: 0, name, ..
                    }
                    | EventKind::LandPlayed {
                        player: 0, name, ..
                    } => name.clone(),
                    _ => continue,
                };
                *plays.entry(name.clone()).or_default() += 1;
                seen.insert(name);
            }
            for n in seen {
                *games_with.entry(n).or_default() += 1;
            }
        }
    }
    let face_names = |d: &CardDef| -> Vec<String> {
        d.faces
            .iter()
            .map(|f| f.name.clone())
            .chain(std::iter::once(d.name.clone()))
            .collect()
    };
    let play_weighted = games.map(|_| {
        let mut w = BTreeMap::new();
        let mut sum = 0u32;
        for (d, _, _) in cards {
            let p: u32 = face_names(d)
                .iter()
                .map(|n| plays.get(n).copied().unwrap_or(0))
                .sum();
            *w.entry(format!("{:?}", d.tier)).or_insert(0u32) += p;
            sum += p;
        }
        w.into_iter()
            .map(|(k, v)| {
                (
                    k,
                    if sum == 0 {
                        0.0
                    } else {
                        100.0 * v as f64 / sum as f64
                    },
                )
            })
            .collect()
    });
    let mut flagged = vec![];
    for (d, _, is_cmd) in cards {
        if d.tier == Tier::A {
            continue;
        }
        let mut note = d.notes.join("; ");
        let inert: Vec<String> = d
            .faces
            .iter()
            .flat_map(|f| f.lines.iter())
            .filter(|l| l.status == LineStatus::Unparsed)
            .map(|l| l.text.chars().take(90).collect())
            .collect();
        if !inert.is_empty() {
            note = format!("{note}. Inert: \"{}\"", inert.join("\" | \""));
        }
        let play_rate = games.map(|_| {
            face_names(d)
                .iter()
                .map(|n| games_with.get(n).copied().unwrap_or(0))
                .max()
                .unwrap_or(0) as f64
                / n_games.max(1) as f64
        });
        flagged.push(FlaggedCard {
            name: d.name.clone(),
            tier: d.tier,
            note,
            sensitivity: sensitivity(d, *is_cmd).into(),
            play_rate,
        });
    }
    let rank = |s: &str| match s {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    };
    flagged.sort_by(|a, b| {
        rank(&a.sensitivity)
            .cmp(&rank(&b.sensitivity))
            .then(b.tier.cmp(&a.tier))
            .then(a.name.cmp(&b.name))
    });
    FidelityReport {
        compiler: mtg_engine::behavior::COMPILER_VERSION.into(),
        cards: total as usize,
        percent_tier_a: pct(by_tier[0]),
        percent_tier_b: pct(by_tier[1]),
        percent_tier_c: pct(by_tier[2]),
        percent_tier_x: pct(by_tier[3]),
        play_weighted_by_tier: play_weighted,
        flagged_cards: flagged,
        by_source: {
            let mut m = BTreeMap::new();
            for (d, n, _) in cards {
                *m.entry(d.script.clone()).or_insert(0) += n;
            }
            m
        },
        unresolved_removed: removed.to_vec(),
        unvalidated_interactions: vec![],
        policy: policy.into(),
        engine: "ours".into(),
        engine_note: String::new(),
    }
}

impl FidelityReport {
    pub fn to_text(&self, max_flagged: usize) -> String {
        let mut s = format!(
            "Fidelity ({}, policy {}): {} cards. Tier A {:.0}%, B {:.0}%, C {:.0}%, X {:.0}%\n",
            self.compiler,
            self.policy,
            self.cards,
            self.percent_tier_a,
            self.percent_tier_b,
            self.percent_tier_c,
            self.percent_tier_x
        );
        if let Some(w) = &self.play_weighted_by_tier {
            let parts: Vec<String> = w.iter().map(|(k, v)| format!("{k} {v:.0}%")).collect();
            s.push_str(&format!("Card plays by tier: {}\n", parts.join(", ")));
        }
        if !self.by_source.is_empty() {
            let parts: Vec<String> = self
                .by_source
                .iter()
                .map(|(k, v)| format!("{k} {v}"))
                .collect();
            s.push_str(&format!("Script source by card: {} (Forge-translated scripts are cross-checked against the parser only where both compile)\n", parts.join(", ")));
        }
        if !self.unresolved_removed.is_empty() {
            s.push_str(&format!(
                "Removed (unresolved): {}\n",
                self.unresolved_removed.join(", ")
            ));
        }
        let high = self
            .flagged_cards
            .iter()
            .filter(|f| f.sensitivity == "high")
            .count();
        s.push_str(&format!(
            "{} cards not exact ({} could plausibly change conclusions):\n",
            self.flagged_cards.len(),
            high
        ));
        for f in self.flagged_cards.iter().take(max_flagged) {
            let pr = f
                .play_rate
                .map(|p| format!(", played in {:.0}% of games", 100.0 * p))
                .unwrap_or_default();
            s.push_str(&format!(
                "  [{:?}] {} ({} sensitivity{}): {}\n",
                f.tier, f.name, f.sensitivity, pr, f.note
            ));
        }
        if self.flagged_cards.len() > max_flagged {
            s.push_str(&format!(
                "  ... {} more (use --json for the full list)\n",
                self.flagged_cards.len() - max_flagged
            ));
        }
        s
    }
}

/// Pool-wide coverage: tier counts and the most common inert line templates.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Coverage {
    pub compiler: String,
    pub cards: usize,
    pub by_tier: BTreeMap<String, usize>,
    /// Tier counts weighted by popularity (1 / EDHREC rank) — a proxy for how often decks use them.
    pub popularity_weighted: BTreeMap<String, f64>,
    pub top_inert_templates: Vec<(String, usize)>,
}

/// Normalize a rules line into a template: numbers -> N, mana symbols -> {M}.
pub fn template(line: &str) -> String {
    let mut out = String::new();
    let mut in_brace = false;
    let mut prev_digit = false;
    for ch in line.chars() {
        if ch == '{' {
            in_brace = true;
            out.push_str("{M}");
            continue;
        }
        if in_brace {
            if ch == '}' {
                in_brace = false;
            }
            continue;
        }
        if ch.is_ascii_digit() {
            if !prev_digit {
                out.push('N');
            }
            prev_digit = true;
            continue;
        }
        prev_digit = false;
        out.push(ch);
    }
    out.replace("{M}{M}", "{M}").replace("{M}{M}", "{M}")
}

pub fn pool_coverage(defs: &[(CardDef, Option<u32>)], top: usize) -> Coverage {
    let mut by_tier: BTreeMap<String, usize> = BTreeMap::new();
    let mut pw: BTreeMap<String, f64> = BTreeMap::new();
    let mut templates: BTreeMap<String, usize> = BTreeMap::new();
    let mut wsum = 0.0;
    for (d, rank) in defs {
        let k = format!("{:?}", d.tier);
        *by_tier.entry(k.clone()).or_default() += 1;
        let w = rank.map(|r| 1.0 / (r as f64 + 50.0)).unwrap_or(0.0);
        *pw.entry(k).or_default() += w;
        wsum += w;
        for f in &d.faces {
            for l in &f.lines {
                if l.status == LineStatus::Unparsed {
                    *templates.entry(template(&l.text)).or_default() += 1;
                }
            }
        }
    }
    for v in pw.values_mut() {
        *v = 100.0 * *v / wsum.max(1e-9);
    }
    let mut t: Vec<(String, usize)> = templates.into_iter().collect();
    t.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    t.truncate(top);
    Coverage {
        compiler: mtg_engine::behavior::COMPILER_VERSION.into(),
        cards: defs.len(),
        by_tier,
        popularity_weighted: pw,
        top_inert_templates: t,
    }
}
