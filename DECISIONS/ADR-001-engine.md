# ADR-001: Build our own rules engine (Forge/XMage kept as reference engines)

Status: accepted (Phase 0). Date: 2026-11-19.

## Context
We need a headless, deterministic, fast Commander engine with a narrow API
(`new_game / legal_actions / apply / view_for / snapshot / restore / hash / explain`),
per-decision pilot control, seeded named RNG streams, and fidelity tiers per card.

## Options considered

| | Forge | XMage | Own engine (Rust) |
|---|---|---|---|
| License | GPL-3.0 | MIT | ours |
| Card coverage | ~all cards, scripted in a text DSL | ~all cards, Java classes | starts near zero; grows via parser + scripts |
| Headless | yes (`sim` mode, AI vs AI) | possible; built around client/server | yes, by design |
| Per-decision external control | hard: AI is wired into the game loop | test framework can script choices; no general external pilot API | first-class |
| Determinism | global RNG; seeding not a supported contract | not a supported contract | named seeded streams, byte-identical logs (tested) |
| Speed (goldfish) | seconds per game (JVM, AI overhead) | similar | 80 random-action multiplayer games/s on 4 cores (~1,000 actions per game, events on); goldfish games are shorter. Measured; not yet optimized |
| Hackability | large Java codebase | large Java codebase | small, typed, ours |

Evidence: the Forge/XMage columns come from desk review of their documentation and source layout. They
were not run in this environment, so their speed and determinism are unmeasured. Our engine's numbers are measured.

## Decision
Build our own engine in Rust. Keep the engine API narrow so a wrapped backend could
be added behind it later. Use Forge and/or XMage as **reference engines for
differential testing** (spec 13.4), run as separate processes, so no license mixing occurs.

## Consequences
- Card coverage is the main project risk (see risk register R1). Mitigations: rule-based
  parser, fidelity tiers, stub policy, manual overrides, and possibly importing an
  existing card-script corpus, depending on ADR-012.
- Rules fidelity must be earned through tests (scenario, fuzz, differential).

## Revisit if
- Coverage stalls below the Phase 2 target (top few thousand cards at tier A/B) after the
  parser and script work, **and** the license decision (ADR-012) permits using an existing
  card corpus or wrapping an engine.
