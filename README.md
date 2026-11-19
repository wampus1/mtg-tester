# mtg-tester

A deck-agnostic Commander playtesting simulator: import a decklist, run thousands of seeded
games, and get speed, mana and consistency statistics with confidence intervals, a fidelity
report of which cards are simulated exactly, and step-by-step replays.

Status: Phases 0-1 complete, Phases 2-3 partly done. See [STATUS.md](STATUS.md).

```bash
cargo build --release
./target/release/mtg cards update                      # download Scryfall data (~25 MB)
./target/release/mtg validate fixtures/decks/urza-artifacts.txt
./target/release/mtg plan fixtures/decks/urza-artifacts.txt
./target/release/mtg run fixtures/decks/urza-artifacts.txt --games 1000 --seed 1
./target/release/mtg replay runs/urza-artifacts-s1 --game 3
./target/release/mtg coverage fixtures/decks/urza-artifacts.txt
```

Card data is provided by [Scryfall](https://scryfall.com). Card names and text are property of
Wizards of the Coast; this is unofficial Fan Content. No card images are distributed.
Results are simulations with stated limitations and do not predict real-table outcomes.

Non-goals (v1): online-client automation, non-Commander formats, digital-only mechanics,
Un-cards that need out-of-game actions, a polished consumer UI.
