# Getting started

## The easy way: ready-to-run download (no setup)

1. On the GitHub page, click **Releases** (right side) → **Latest build**.
2. Download the zip for your system: `mtg-tester-windows.zip`, `mtg-tester-mac-apple-silicon.zip`
   (M1/M2/M3/M4 Macs), `mtg-tester-mac-intel.zip` or `mtg-tester-linux.zip`.
3. Unzip it.
4. Windows: double-click `mtg.exe` (or open Command Prompt in the folder and type `mtg`).
   Mac/Linux: open a terminal in the folder and type `./mtg`.

The first start downloads the card database (about 25 MB). Then your browser opens the program.
`START-HERE.txt` in the zip explains the one-time security prompts on Windows and Mac.

## Building from source

You need two free tools installed once: **Git** and **Rust**. Everything else is downloaded by
the program.

## 1. Install the tools (one time)

- **Windows**
  1. Install Git from https://git-scm.com/download/win (accept the defaults).
  2. Install Rust from https://rustup.rs: download `rustup-init.exe` and run it. If it asks for
     the "Visual Studio C++ Build Tools", let it install them (choose the default option).
  3. Close and reopen your terminal (PowerShell) afterwards.
- **Mac**
  1. Open Terminal and run `xcode-select --install` (installs Git and a compiler).
  2. Install Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`, then press
     Enter to accept the defaults. Close and reopen Terminal.
- **Linux**: install `git` and `build-essential` (or your distribution's equivalent), then Rust
  with the same `curl ... | sh` command as on Mac.

Check: `git --version` and `cargo --version` both print a version number.

## 2. Get the code

On the GitHub page (https://github.com/wampus1/mtg-tester):

1. The newest work is on the branch **`claude/inspiring-pascal-knsrvh`**, not on `main`. Click the
   branch selector (top left, it says `main`) and pick that branch.
2. Click the green **Code** button and copy the HTTPS address.

In a terminal, go to the folder where you want the project (for example your Documents
folder), then run:

    git clone -b claude/inspiring-pascal-knsrvh https://github.com/wampus1/mtg-tester
    cd mtg-tester

(Alternative without Git: **Code → Download ZIP** with the branch selected, unzip it, and open a
terminal in the unzipped folder.)

## 3. Build it (first time takes a few minutes)

    cargo build --release

The program is now at `target/release/mtg` (Windows: `target\release\mtg.exe`). In the commands
below, Windows users write `.\target\release\mtg.exe` instead of `./target/release/mtg`.

## 4. Download the card data (one time, about 25 MB)

    ./target/release/mtg cards update

## 5. Optional but recommended: better card coverage

These three commands download Forge's card scripts (about 30,000 small files) and index them.
Without them, many cards are only partly simulated.

    git clone --depth 1 --filter=blob:none --sparse https://github.com/Card-Forge/forge .cache/forge/repo
    git -C .cache/forge/repo sparse-checkout set forge-gui/res/cardsfolder forge-gui/res/tokenscripts
    ./target/release/mtg scripts import-forge .cache/forge/repo/forge-gui/res --commit "$(git -C .cache/forge/repo rev-parse HEAD)"

On Windows PowerShell, use this for the last line:

    .\target\release\mtg.exe scripts import-forge .cache/forge/repo/forge-gui/res --commit (git -C .cache/forge/repo rev-parse HEAD)

## 6. Start the program

    ./target/release/mtg

It opens http://127.0.0.1:8080 in your browser (if not, open that address yourself). From there:

- **Import deck**: paste a decklist (or a Moxfield/Archidekt link) and press *Import deck*. You
  see how every line was matched, whether the deck is legal, and how many of its cards are fully
  simulated.
- Press **Run** on that page to simulate games (1,000 by default). Choose an opponent level to
  test against interaction, or "goldfish" for no opponents.
- **Runs**: every finished run, with its report. Click an example game to watch a turn-by-turn
  replay with the reason for each play.

Stop the server with Ctrl+C in the terminal. Next time you only need steps 6 (and the `cd
mtg-tester` to get into the folder).

## Updating to newer versions

    git pull
    cargo build --release

## Command line instead of the browser

    ./target/release/mtg run mydeck.txt --games 1000          # simulate and write a report to runs/
    ./target/release/mtg compare deckA.txt deckB.txt          # which version is faster, and is it real?
    ./target/release/mtg resilience mydeck.txt --preset mid   # how it holds up against interaction
    ./target/release/mtg optimize mydeck.txt                  # suggested swaps, validated
    ./target/release/mtg --help                               # everything else
