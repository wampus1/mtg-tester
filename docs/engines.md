# Engines

`mtg run` plays games in one of two engines:

- **ours** — the deterministic Rust engine with our heuristic pilot, per-card fidelity tiers,
  anomaly checks and exact replays.
- **forge** — Forge's rules engine and AI, run headless (`forge sim`). Used for decks with cards
  our engine can't fully play (tier C/X). Its game logs are parsed into the same game summaries,
  so the report has the same speed and consistency metrics. Opponents are passive (a commander
  that can't be cast and 99 Wastes), matching our goldfish.

`--engine auto` (the default) uses Forge when the deck has unsupported cards and Forge is
installed (without Forge, the report says those cards ran as stubs), and caps those runs at 300
games; Ironsmith runs only with `--engine ironsmith`; `--engine forge` plays the full count.

Games run through our own Forge runner, `tools/forge/GoldfishSim.java` (compiled against the
Forge jar on first use; `forge sim` is the fallback when `javac` is missing). Compared with
`forge sim` it is about 7 times faster (about 21 four-player goldfish games a minute on 4 cores,
against 3): the passive opponents skip Forge's AI, Forge loads once per process with card scripts
read lazily, and it uses its own Forge user directory. Each game is seeded on its own (game i:
seed + i) and replays exactly. It also reports the deck's board at the end of each turn (lands,
mana sources, hand, creatures, power, artifacts), so the per-turn metrics are filled in. Forge's
AI takes the free Commander mulligan much more readily than our pilot, which shows in the
mulligan rate. Each passive opponent starts with one harmless creature (an Ornithopter, which
never attacks or blocks): Forge's AI does not cast a creature whose enter trigger has no target
it wants (Lagrella, the Magpie; Man-o'-War), so with empty opposing boards such cards were never
cast. Removal may now be spent on those Ornithopters, much as it would be on a real board.
`--life 30` sets everyone's starting life (Pauper EDH); Forge still uses 21 commander damage. Scripted opponents (`--preset`) run in our engine only.
`MTG_FORGE_JOBS` sets the number of Forge processes (each a JVM with a 2 GB heap).

`mtg crosscheck <deck>` plays the deck in both engines and compares speed, consistency and the
share of games each card was played in. Pilots differ, so a gap can come from play skill as well
as rules; a card one engine plays often and the other almost never is worth a look.

## Installing Forge

Forge is found at `$MTG_FORGE_HOME` or `.cache/forge/repo` (a full Forge source checkout).
Build it once with Java 17+ and Maven:

    mvn -DskipTests -Dcheckstyle.skip -pl forge-gui-desktop -am package

## Ironsmith

`--engine ironsmith` plays the games in [Ironsmith](https://github.com/Chiplis/ironsmith), a Rust
engine that compiles every card from its Oracle text, through a small goldfish tool
(`tools/ironsmith/goldfish.rs`): a greedy pilot (a land, then the most expensive castable spell,
repeated; each activated ability once a turn; everything attacks the opponent with the lowest
life). It is much weaker than Forge's AI or our pilot, so kill turns run later; use it to check
that a deck's cards work, not to judge its speed.

Setup (Ironsmith checkout at `../ironsmith` or `$MTG_IRONSMITH_HOME`; tested at the commit in
`tools/ironsmith/IRONSMITH_COMMIT`):

    python3 scripts/download_scryfall_cards.py --out cards.json --metadata-out cards.json.scryfall-bulk-data.json --status-out /tmp/dl
    cargo run --release -p ironsmith-registry-sync --bin sync_registry_db -- --cards cards.json --db-path reports/engine-status.sqlite3
    cp <mtg-tester>/tools/ironsmith/goldfish.rs crates/ironsmith-tools/src/bin/
    # add a [[bin]] goldfish entry to crates/ironsmith-tools/Cargo.toml, then:
    CARGO_BUILD_JOBS=2 cargo build --release -p ironsmith-tools --bin goldfish

(The engine crate needs several GB of memory to compile; two jobs fit in 16 GB.)

### Ironsmith verification (2026-11-23, commit in `tools/ironsmith/IRONSMITH_COMMIT`)

- Coverage: 32,642 of 32,643 Commander-legal cards (our Scryfall snapshot) are in Ironsmith's
  registry and compile in strict mode (no unsupported fallback). Missing: `"Name Sticker" Goblin`
  (Unfinity sticker card). One registry card fails to parse: Temple of Khonshu (not yet legal).
- Text fidelity: Ironsmith renders each compiled card back to English; average semantic
  similarity to the Oracle text is 0.9998. The lowest-scoring cards (0.990) that were read by
  hand differ in wording only (e.g. "Clash of Elements", "Giant Oyster", "Magnetic Web").
- Behavior: Ironsmith's port of XMage's card tests (an independent engine's test suite):
  5,612 passed, 14 failed, 2 skipped of 5,628 (99.75%). Failing: Doubling Cube (hangs),
  New Perspectives (3: free cycling with 7+ cards), Akroma's Vengeance cycling with New
  Perspectives, Danitha Benalia's Hope (equipment from hand, exiled), conditional "play from
  another zone" effects (2), Knowledge Pool, Henzie "Toolbox" Torre (blitz from command zone),
  Smuggler's Share (2), Mariposa Military Base (radiation), Ulamog the Infinite Gyre (disabled
  zone-change effect).
