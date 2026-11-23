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
