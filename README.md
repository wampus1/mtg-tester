# mtg-tester

A deck-agnostic Commander playtesting simulator: import a decklist, run thousands of seeded
games, and get speed, mana and consistency statistics with confidence intervals, a fidelity
report of which cards are simulated exactly, and step-by-step replays.

Status: Phases 0-1 complete; first versions of Phases 2-5 and 7. See [STATUS.md](STATUS.md).
License: GPL-3.0 (see LICENSE and NOTICE).

```bash
cargo build --release
./target/release/mtg cards update                      # download Scryfall data (~25 MB)
./target/release/mtg validate fixtures/decks/urza-artifacts.txt
./target/release/mtg plan fixtures/decks/urza-artifacts.txt
./target/release/mtg run fixtures/decks/urza-artifacts.txt --games 1000 --seed 1
./target/release/mtg replay runs/urza-artifacts-s1 --game 3
./target/release/mtg coverage fixtures/decks/urza-artifacts.txt
# Optional: use Forge's card scripts (GPL-3.0) for better coverage
git clone --depth 1 --filter=blob:none --sparse https://github.com/Card-Forge/forge .cache/forge/repo
git -C .cache/forge/repo sparse-checkout set forge-gui/res/cardsfolder forge-gui/res/tokenscripts
./target/release/mtg scripts import-forge .cache/forge/repo/forge-gui/res --commit "$(git -C .cache/forge/repo rev-parse HEAD)"
./target/release/mtg compare fixtures/decks/urza-artifacts.txt fixtures/decks/urza-artifacts-b.txt --games 1000
./target/release/mtg resilience fixtures/decks/urza-artifacts.txt --preset mid
./target/release/mtg pod fixtures/decks/urza-artifacts.txt fixtures/decks/reference/*.txt --games 500
./target/release/mtg optimize fixtures/decks/urza-artifacts.txt --max-swaps 3
```

## Install with the Forge engine

Decks with cards our engine can't fully play run in [Forge](https://github.com/Card-Forge/forge)
(see [docs/engines.md](docs/engines.md)). Needs Rust, Git, Java 17+ (with `javac`) and Maven.
Use a full Forge clone (the sparse one above has card scripts only and cannot be built):

```bash
git clone -b claude/inspiring-pascal-knsrvh https://github.com/wampus1/mtg-tester.git
cd mtg-tester
cargo build --release
./target/release/mtg cards update
git clone --depth 1 https://github.com/Card-Forge/forge .cache/forge/repo
(cd .cache/forge/repo && mvn -q -DskipTests -Dcheckstyle.skip -pl forge-gui-desktop -am package)
./target/release/mtg scripts import-forge .cache/forge/repo/forge-gui/res --commit "$(git -C .cache/forge/repo rev-parse HEAD)"
./target/release/mtg run fixtures/decks/urza-artifacts.txt --games 300
```

Card behavior partly comes from translated [Forge](https://github.com/Card-Forge/forge) scripts (GPL-3.0).
Card data is provided by [Scryfall](https://scryfall.com). Card names and text are property of
Wizards of the Coast; this is unofficial Fan Content. No card images are distributed.
Results are simulations with stated limitations and do not predict real-table outcomes.

Non-goals (v1): online-client automation, non-Commander formats, digital-only mechanics,
Un-cards that need out-of-game actions, a polished consumer UI.
