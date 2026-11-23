# Engines

`mtg run` plays games in one of two engines:

- **ours** — the deterministic Rust engine with our heuristic pilot, per-card fidelity tiers,
  anomaly checks and exact replays.
- **forge** — Forge's rules engine and AI, run headless (`forge sim`). Used for decks with cards
  our engine can't fully play (tier C/X). Its game logs are parsed into the same game summaries,
  so the report has the same speed and consistency metrics. Opponents are passive (a commander
  that can't be cast and 99 Wastes), matching our goldfish.

`--engine auto` (the default) uses Forge when the deck has unsupported cards and Forge is
installed, and caps those runs at 200 games (Forge plays a few games per minute per core);
`--engine forge` plays the full count. Scripted opponents (`--preset`) run in our engine only.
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
