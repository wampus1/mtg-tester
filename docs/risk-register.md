# Risk register

Rating: likelihood x impact (H/M/L). Updated 2026-11-19 (end of Phase 1).

| # | Risk | L | I | Mitigation / status |
|---|---|---|---|---|
| R1 | Card coverage long tail never converges. Measured now: 4.2% of commander-legal cards at tier A (5.1% popularity-weighted). | H | H | Phase 2 parser + DSL, prioritized by the coverage report's inert-template list; stub policy; overrides; licensing decision (ADR-012) may allow importing a card corpus. |
| R2 | LLM-compiled scripts subtly wrong | M | H | Not started. Validators, round-trip text check, generated scenario tests, review queue, content hashes. |
| R3 | Pilot weakness biases results | H | H | Not started (Phase 3). Multiple pilots, benchmark positions, reasoning logs. |
| R4 | Opponent models are guesses | H | M | Phase 5. Provenance docs, editable presets, sensitivity runs. |
| R5 | Too slow for statistical power | L | M | Random-action games run at ~48 games/s with invariant checks after every action; faster without. Profile in Phase 3. |
| R6 | Rules complexity (layers, replacement effects) forces rewrites | M | H | Layer pipeline exists (6, 7c); replacement-effect framework not built yet. Design it in Phase 2 before triggers multiply. |
| R7 | Optimizer overfits goldfish | M | M | Phase 7: hold-out scenarios, labels. |
| R8 | Misleading precision | M | H | Fidelity report is mandatory in every result (implemented); CIs from Phase 3. |
| R9 | Licensing / IP | M | H | ADR-012 open; no images; attribution in README. |
| R10 | Scope creep | M | M | Non-goals in README. |
| R11 | Deck-site URL import breaks (Moxfield/Archidekt API changes or blocks bots) | H | L | Text/CSV/.dek import always works; URL import fails with a clear next step. Moxfield URL import has not been tested against the live site yet. |
| R12 | Stubbed spells make goldfish numbers meaningless for spell-heavy decks | H | H | Fidelity report with play-weighted tiers; Phase 2 targets draw/ramp/removal/token templates first. |
