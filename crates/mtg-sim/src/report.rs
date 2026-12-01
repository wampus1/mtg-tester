//! Markdown report: one-page summary followed by the full detail.
use crate::fidelity::FidelityReport;
use crate::manifest::Manifest;
use crate::metrics::GoldfishResults;
use crate::stats::MetricResult;

fn pct(m: &MetricResult) -> String {
    format!(
        "{:.0}% ({:.0}–{:.0}%)",
        100.0 * m.value,
        100.0 * m.ci_low,
        100.0 * m.ci_high
    )
}
fn num(m: &MetricResult) -> String {
    if m.value.is_nan() {
        "n/a".into()
    } else {
        format!("{:.1} ({:.1}–{:.1})", m.value, m.ci_low, m.ci_high)
    }
}
fn bar(p: f64, width: usize) -> String {
    let k = (p * width as f64).round() as usize;
    format!("{}{}", "#".repeat(k), ".".repeat(width.saturating_sub(k)))
}

pub fn markdown(
    m: &Manifest,
    r: &GoldfishResults,
    f: &FidelityReport,
    anomalies: &[crate::anomaly::Anomaly],
    elapsed: f64,
    run_dir: &str,
) -> String {
    let mut s = String::new();
    let sc = &m.scenario;
    let exact_plays = f
        .play_weighted_by_tier
        .as_ref()
        .and_then(|w| w.get("A"))
        .copied()
        .unwrap_or(0.0);
    let approx_plays = f
        .play_weighted_by_tier
        .as_ref()
        .and_then(|w| w.get("B"))
        .copied()
        .unwrap_or(0.0);
    s.push_str(&format!("# Goldfish report: {}\n\n", m.deck.name));
    s.push_str(&format!(
        "{} games ({} crashed) against {} passive opponents at {} life, turn limit {}. Ran in {:.1} s ({:.0} games/min).\n\n",
        r.games,
        r.crashed.len(),
        sc.opponents,
        sc.opponent_life,
        sc.turn_limit,
        elapsed,
        r.games as f64 / elapsed.max(1e-9) * 60.0
    ));
    let ext = match f.engine.as_str() {
        "forge" => Some(("Forge", "Forge's engine and AI")),
        "ironsmith" => Some(("Ironsmith", "Ironsmith's engine with a greedy pilot")),
        _ => None,
    };
    if let Some((name, what)) = ext {
        s.push_str(&format!(
            "**Played by {what}** ({}). Card fidelity below describes our engine's support for this deck, not {name}'s.\n\n",
            f.engine_note
        ));
    } else if !f.engine_note.is_empty() {
        s.push_str(&format!("**Note:** {}.\n\n", f.engine_note));
    }
    s.push_str("## Summary\n\n");
    let k10 = r.kill_by_turn.get(9).map(pct).unwrap_or_default();
    let med = &r.median_kill_turn;
    let med_s = if med.value > sc.turn_limit as f64 {
        format!("no kill within {} turns in most games", sc.turn_limit)
    } else {
        format!(
            "median kill turn {:.0} (95% CI {:.0}–{:.0})",
            med.value, med.ci_low, med.ci_high
        )
    };
    s.push_str(&format!(
        "- Speed: {med_s}; killed the table by turn 10 in {k10} of games.\n"
    ));
    s.push_str(&format!(
        "- Commander: cast by turn 4 in {} of games; median first cast turn {}.\n",
        r.commander_cast_by_turn.get(3).map(pct).unwrap_or_default(),
        num(&r.commander_cast_median)
    ));
    s.push_str(&format!(
        "- Consistency: mulligan rate {}, mana screw {}, color screw {}, flood {}.\n",
        pct(&r.mulligan_rate),
        pct(&r.mana_screw),
        if ext.is_some() {
            "not measured (external engine)".to_string()
        } else {
            pct(&r.color_screw)
        },
        pct(&r.flood)
    ));
    if let Some((name, _)) = ext {
        s.push_str(&format!("- Fidelity: every card was played by {name}'s rules engine; our engine's per-card tiers do not apply to these games.\n"));
    } else {
        s.push_str(&format!(
            "- Fidelity: {:.0}% of card plays were exactly implemented (tier A), {:.0}% approximated (B), the rest stubs. {} cards are not exact; {} of them could plausibly change these conclusions.\n",
            exact_plays,
            approx_plays,
            f.flagged_cards.len(),
            f.flagged_cards.iter().filter(|c| c.sensitivity == "high").count()
        ));
    }
    if let Some(top) = r.failures.first() {
        s.push_str(&format!("- Most common reason for slow games: {} ({:.0}% of the {} slower-than-median games).\n", top.cause, 100.0 * top.share_of_slow, r.failures.iter().map(|x| x.games).sum::<usize>()));
    }
    let real: Vec<&crate::anomaly::Anomaly> = anomalies
        .iter()
        .filter(|a| !a.kind.starts_with("info"))
        .collect();
    if ext.is_some() {
        s.push_str("- Anomaly checks: not run (they inspect our engine's game records).\n");
    } else if real.is_empty() {
        s.push_str("- Anomaly checks: none triggered (crashes, never-cast cards, implausible kills, runaway games, engine warnings, determinism re-check of 5 games).\n");
    } else {
        s.push_str(&format!(
            "- Investigate: {} anomaly item(s), listed below under 'Investigate'.\n",
            real.len()
        ));
    }
    if let Some((name, _)) = ext {
        s.push_str(&format!("\nThis is a simulation with stated limits: passive opponents (no blockers, removal or interaction) and {name}'s pilot. It does not predict real-table results.\n\n"));
    } else {
        s.push_str("\nThis is a simulation with stated limits: passive opponents (no blockers, removal or interaction), a heuristic pilot, and stubbed cards listed under Fidelity. It does not predict real-table results.\n\n");
    }
    s.push_str(&format!(
        "Versions: {} / {} / {} / {} / card data {}. Seed {}. Reproduce: `mtg run --manifest {}/manifest.json`.\n\n",
        m.engine_version, m.compiler_version, m.pilot_version, m.tagger_version, m.data_snapshot, m.master_seed, run_dir
    ));
    s.push_str("## Kill turn (cumulative)\n\n| Turn | Killed by turn | 95% CI | |\n|---:|---:|---:|:---|\n");
    for (i, k) in r.kill_by_turn.iter().enumerate() {
        if i + 1 > 15 {
            break;
        }
        s.push_str(&format!(
            "| {} | {:.1}% | {:.1}–{:.1}% | `{}` |\n",
            i + 1,
            100.0 * k.value,
            100.0 * k.ci_low,
            100.0 * k.ci_high,
            bar(k.value, 30)
        ));
    }
    s.push_str(&format!("\nn = {} games. Median kill turn {} (censored: no-kill games count as turn {}). First opponent eliminated: median turn {}. Mean kill turn when a kill happened: {}.\n", r.games, num(med), sc.turn_limit + 1, num(&r.first_kill_median), num(&r.mean_kill_turn_when_killed)));
    s.push_str(&format!(
        "Between-batch medians (5 interleaved batches): {:?}.\n\n",
        r.batch_medians
    ));
    s.push_str(
        "## Mana and consistency\n\n| Metric | Value (95% CI) | Definition |\n|---|---:|---|\n",
    );
    for x in [&r.mulligan_rate, &r.mana_screw, &r.color_screw, &r.flood]
        .into_iter()
        .filter(|x| !(ext.is_some() && x.metric == "color_screw"))
    {
        s.push_str(&format!(
            "| {} | {} | {} |\n",
            x.metric,
            pct(x),
            x.definition
        ));
    }
    s.push_str("\n| Turn | Land drop made | Commander cast by turn |\n|---:|---:|---:|\n");
    for t in 0..8 {
        s.push_str(&format!(
            "| {} | {} | {} |\n",
            t + 1,
            r.land_drop_by_turn.get(t).map(pct).unwrap_or_default(),
            r.commander_cast_by_turn.get(t).map(pct).unwrap_or_default()
        ));
    }
    s.push_str("\n## Board and mana timeline (averages at the start of each main phase)\n\n| Turn | n | Lands | Mana available | Mana spent | Artifacts | Creatures | Power | Hand | Damage dealt |\n|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    for t in &r.timeline {
        s.push_str(&format!(
            "| {} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} |\n",
            t.turn,
            t.n,
            t.lands,
            t.mana_available,
            t.mana_spent,
            t.artifacts,
            t.creatures,
            t.power,
            t.hand,
            t.damage
        ));
    }
    s.push_str(&format!("\n## Why games were slow\n\nSlow = no kill or kill after turn {:.0} (the median).\n\n| Cause | Games | Share of slow games | Example games (replay with `mtg replay {} --game N`) |\n|---|---:|---:|---|\n", r.slow_threshold, run_dir));
    for fr in &r.failures {
        s.push_str(&format!(
            "| {} | {} | {:.0}% | {} |\n",
            fr.cause,
            fr.games,
            100.0 * fr.share_of_slow,
            fr.examples
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    s.push_str("\n## Card performance\n\nCast rate = share of games where the card was cast or played. Dead = seen by turn 6 but never cast. The kill-turn comparison is naive: cards cast early often appear in games that were already going well.\n\n| Card | Seen by T6 | Cast rate | Mean cast turn | Dead | Kill turn if cast by T4 / otherwise |\n|---|---:|---:|---:|---:|---:|\n");
    for c in r.cards.iter().take(40) {
        s.push_str(&format!(
            "| {} | {:.0}% | {:.0}% | {} | {} | {} |\n",
            c.name,
            100.0 * c.seen_by_6,
            100.0 * c.cast_rate,
            c.mean_cast_turn
                .map(|x| format!("{x:.1}"))
                .unwrap_or("-".into()),
            c.dead_rate
                .map(|x| format!("{:.0}%", 100.0 * x))
                .unwrap_or("-".into()),
            match (c.kill_turn_if_cast_by_4, c.kill_turn_otherwise) {
                (Some(a), Some(b)) => format!("{a:.1} / {b:.1}"),
                _ => "-".into(),
            }
        ));
    }
    if !anomalies.is_empty() {
        s.push_str("\n## Investigate\n\nThese patterns usually indicate a simulator problem (engine, card script or pilot), not a property of the deck.\n\n");
        for a in anomalies {
            s.push_str(&format!(
                "- [{}] {}{}\n",
                a.kind,
                a.message,
                if a.games.is_empty() {
                    String::new()
                } else {
                    format!(
                        " (games {})",
                        a.games
                            .iter()
                            .map(|g| g.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            ));
        }
    }
    s.push_str("\n## Fidelity\n\n```\n");
    s.push_str(&f.to_text(60));
    s.push_str("```\n\n## Manifest\n\n```json\n");
    let mut mm = serde_json::to_value(m).unwrap();
    mm["deck"] = serde_json::json!(format!(
        "{} ({} cards, id {})",
        m.deck.name,
        m.deck.total_count(),
        m.deck.id
    ));
    mm["plan"] = serde_json::json!(format!(
        "plan profile for {} ({})",
        m.plan.deck_name, m.plan.generated_by
    ));
    s.push_str(&serde_json::to_string_pretty(&mm).unwrap());
    s.push_str("\n```\n(The full manifest, with the embedded deck and plan profile, is in manifest.json.)\n");
    s
}
