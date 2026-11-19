# Status — 2026-11-19

## Done
**Phase 0 (discovery).** ADR-001 (own Rust engine; Forge/XMage kept as differential-test
references), ADR-002 (Rust), ADR-005 (state/snapshots), ADR-007 (RNG streams), ADR-009
(fidelity tiers). ADR-012 (licensing) is **open, waiting on the owner**. Risk register in
`docs/risk-register.md`.

**Phase 1 (foundations), exit criteria met.**
- Card Data Service: Scryfall Oracle Cards + Rulings → versioned snapshot (35,420 cards, 1,109
  tokens, 80,928 rulings; id `4df5bb3a77548cb6`). Exact, face-name, prefix and fuzzy name
  resolution. Import from text/Arena/Moxfield/Archidekt text exports, MTGO .dek, CSV; Moxfield
  and Archidekt URLs. A line-by-line resolution report; unresolved lines are kept, never dropped.
- Validation: 100 cards, singleton (with any-number / up-to-N exceptions), color identity,
  banlist, partner/background/doctor pairs, companion presence, Game Changer count with the
  lowest bracket it allows.
- Tagging v1 (`tags-v1`): ~30 role tags from oracle text, with user overrides.
- Rules engine: zones, full turn structure, priority and stack, London mulligan with the free
  first mulligan, mana payment solver, combat (first/double strike, deathtouch, trample with
  free damage division, lifelink, infect, menace, flying/reach, vigilance, haste, defender),
  state-based actions, legend rule, commander tax, commander damage, command-zone return,
  player elimination, safety caps, seeded named RNG streams, events, info-set views,
  snapshot/restore/hash.
- Exit evidence: the mana solver matches a brute-force oracle on 3,000 random instances;
  3,500 random-action games (fixture pool and full pool, 1-4 players) ran 3.6 million
  actions with invariant checks after every action: 0 violations. Replays reproduce games
  exactly (hash and byte-identical event logs).

**Phase 2 (behavior pipeline), in progress.**
- Card Script DSL v1 (JSON, schema-checked): effects, targets, modes, triggers, activated
  abilities, cost reductions, CDAs, tokens. Rule-based parser v1 for the common templates.
- Fidelity tiers per card and per line, deck fidelity reports (by count and by plays), and a
  pool coverage report with the most common inert templates.
- Coverage of 32,643 commander-legal cards: **tier A 13.0% (17.5% popularity-weighted), B 1.0%,
  C 85.8%, X 0.1%.** Phase 2's target (top few thousand cards at A/B) is **not met yet**.

**Phase 3 (pilot and goldfish), first version.**
- Plan Profile v1 (generated from tags, editable JSON), heuristic pilot `heuristic-1` with
  reasons, goldfish scenario (N passive opponents), experiment manifests with embedded deck and
  plan, parallel seeded runs with crash isolation, metrics with CIs, failure taxonomy v1,
  markdown report, `mtg replay` that verifies the recorded state hash.
- Measured: 1,000 goldfish games of the fixture Urza deck in 4.2 s (about 14,000 games/min on 4 cores).
  Rerunning the manifest gives identical results.

## Test suite
`cargo test --release --workspace`: unit tests (mana solver incl. brute force, RNG, parsing,
stats), 13 rules scenarios, 12 effect scenarios, 26 primitive scenarios, fuzz and determinism
tests, and a goldfish reproducibility test. CI workflow in `.github/workflows/ci.yml`.

## Known inaccuracies (read before trusting numbers)
- 49 of the fixture deck's 100 cards are not exact; about half of its card plays are stubs.
  Urza's Construct token is created, but Urza decks' artifact payoffs (Sai's thopters work;
  Retrofitter Foundry, Tezzeret, Wurmcoil's death trigger don't) are partly inert. The reported kill turn
  (median 13) therefore understates the deck.
- Not implemented: replacement-effect framework, layers 1-5, kicker/flashback/other alternative
  costs, planeswalker loyalty abilities, mana abilities with mana costs (filter lands),
  opponent interaction, protection, ward, regeneration, sagas/classes, transform.
- Approximations: "you may" effects are always taken; "any color" mana from spells uses the
  first commander color; scry keeps the original order of cards left on top; conditional
  enters-tapped lands always enter tapped; pain-land damage is modeled as life payment.
- The pilot is a greedy heuristic (no search). No pilot benchmark suite yet.
- Moxfield URL import is implemented but untested against the live site.

## Next
1. Phase 2: parser templates by the coverage report's priority list (kicker, flashback,
   loyalty abilities, "when ~ dies, create...", ETB modal, replacement effects), generated
   scenario tests from rulings, review queue; then Plan Profile edits through `mtg plan`.
2. Phase 3: pilot benchmark positions; profile hot paths.
3. Phase 4: paired-seed A/B comparison (`mtg compare`), sample-size planner, anomaly detector.

## Blocked / needs owner
- ADR-012 licensing choice (see the question in the session report).
