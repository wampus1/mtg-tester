# Status — 2026-11-20

## Done
**Phase 0 (discovery).** ADR-001 (own Rust engine; Forge/XMage kept as differential-test
references), ADR-002 (Rust), ADR-005 (state/snapshots), ADR-007 (RNG streams), ADR-009
(fidelity tiers), ADR-012 (licensing: **GPL-3.0**, decided 2026-11-20). Risk register in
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
- Forge translator `forge-v1`: Forge's GPL-3.0 card scripts (34,480 cards, commit 9b60544) are
  translated with a whitelist; anything unknown stays inert. Per card the better of parser and
  Forge is used. Where both compile exactly (3,725 cards) they are cross-checked: the
  cross-check found and fixed parser bugs (colors and "commander" read as subtypes, channel
  abilities placed on the battlefield, land-creature tokens) and a translator bug
  (`StrictlyOther` read as a subtype), plus an engine bug ("dies" triggers ignoring subtypes).
  2 cards still disagree and are demoted to tier B.
- Coverage of 32,643 commander-legal cards: **tier A 17.6% (22.7% popularity-weighted), B 1.3%,
  C 80.9%, X 0.1%** (was 13.0% / 17.5% with the parser alone). Phase 2's target (top few
  thousand cards at A/B) is **still not met**. `mtg coverage` and the `forge_gaps` example list
  the most common inert constructs.

**Phase 3 (pilot and goldfish), first version.** Plan Profile v1, heuristic pilot, goldfish
scenario, manifests (now recording the script set), metrics with CIs, failure taxonomy,
reports, verified replays. 1,000 goldfish games of the fixture deck: 6.0 s (about 10,000 games/min).

**Phase 4 (statistics and comparison), core done.** `mtg compare`: paired A/B runs with common
random numbers (same seeds, aligned libraries; paired kill-turn correlation 0.94 on the fixture
swap), paired differences with CIs, p-values, labels, sample-size planner, sequential stopping
(`--until-half-width`). Validated: identical decks give zero paired difference; with independent
seeds the false-positive rate stays near 5% (at most 5 of 30, tested); a known slowdown (eight
rocks replaced by Islands) is detected as "strong". Anomaly detector (crashes, never-cast cards,
implausible kills, runaway games, engine warnings, determinism re-check) is in every report; it
catches a seeded uncastable card, and on its first real run it found mana-solver budget
overruns, fixed by symmetry breaking for identical sources. Not done: web UI, graphical replay viewer.

**Phase 5 (interaction and pods), first version.** Scripted archetype opponents (removal with
commander-first targeting, sweepers, counterspells, life clock) with casual/mid/high/cEDH presets
in `data/opponent-presets.json` (author estimates, provenance printed in reports);
`mtg run --preset`, `mtg resilience` (paired goldfish vs disruption: kill-rate change, losses to
the clock, commander removal rate, recovery time, naive commander dependence, top targets);
`mtg pod` for 2-6 real decks with randomized seats (500 four-player games in 15.6 s);
`mtg generate` builds reference decks from popularity and role tags. Not done: opponents acting
with priority, blockers for scripted opponents, threat assessment/politics, TrueSkill gauntlets.

**Phase 7 (optimizer), first version.** `mtg optimize`: weak-card cuts from a baseline run,
role-tag candidates in color identity, paired screening, validation on hold-out seeds in
goldfish and against the mid preset, distinct-card greedy combination re-validated on a second
hold-out set, confidence labels, mechanisms and risks. Guards: never cuts interaction (no
scenario can value it yet), never cuts or adds stubbed cards, mana base locked by default,
Game Changers only at bracket 4+. Not done: budget constraint (no price data), mana base
optimizer, genetic or beam search.

**Tag brain (secondary play intelligence, ADR-013).** Every card gets play tags from its role
tags, its script, Forge's AI hints and the text of lines the engine cannot execute. A knowledge
base of 100 hand-written situational rules (`data/play-knowledge.json`, generated from
`data/gen_play_knowledge.py`) and rules learned from counterfactual rollouts (`mtg learn`,
292 rules from 40 decks, stored in `$MTG_TESTER_DATA/learned-tag-weights.json`) score each
candidate play from those tags and the game state. The pilot leads with this score for cards it
does not understand (tier C/X) and uses it as a light nudge (plan `tag_brain_assist`, default
0.3) for scripted cards. Every pilot reason names the rules that fired. The knowledge base
fingerprint is part of the pilot version in each manifest. `mtg bench`: 9 benchmark positions,
9/9 with the tag brain, 8/9 without. Measured on 5 decks (600 paired games each): kill turn
changes of -0.04 to +0.14 turns; noise on 3 decks, slightly slower on Krenko (+0.06) and
Talrand (+0.14). The cause: the brain gets stub cards cast at sensible times, but the engine
cannot execute stub effects, so goldfish runs cannot reward those plays.

**Game phase and learning (round 2).** The pilot rates the game as early, mid or late (from
turn, mana, life lost and its own clock, plus "closing" and "under pressure" flags) and scales
each card type's value by phase (`data/phase-weights.json`): ramp early, finishers late. The
knowledge base (143 rules) uses phases instead of turn numbers. `mtg learn` now learns per-phase
tag values, situation rules (closing, pressure, behind, ahead, empty hand, flooded) and board
synergy rules, all scored as differences from a tag's usual effect with shrinkage; it ran on 60
decks (goldfish and mid-power disruption). Measured on 5 held-out decks (600 paired games
each): phase on vs off and learned on vs off are both within noise (all differences under
0.1 turns). The benchmark is 11/11 with the tag brain.

**Card coverage (round 3).** Tier A rose from 20.3% to 27.0% of commander-legal cards (28.9% to
33.5% popularity-weighted; tier A or B 44.5% weighted). Added in this round: card filters by
color, keyword, power/toughness/mana value, attacking, legendary, counters, chosen type/color;
fear, intimidate, shadow, horsemanship, skulk, landwalk, protection from colors, exalted;
enter with any counters; per-turn activation limits; graveyard abilities; exile, counter and
untap costs; flicker; Cultivate-style searches; optional effects; variable pumps; scaled
mana; animation (manlands) and crew; general static buffs; sagas; regeneration; modal
activated abilities; chosen creature type/color; playing from the graveyard or top of the
library; more triggers. `explain` example shows why a card is not fully translated; the gap
report ranks missing features by how many cards each one blocks (16,700 cards are blocked by
exactly one missing feature).

**Specific and conditional tags (round 3).** Tags now say what a card does in detail, read
from its script (`removal:creature`, `removal:exile`, `burn:3`, `tokens:2`, `tutor:land`,
`ramp:rock`, `payoff:landfall`, ...; ability and trigger effects carry a context prefix such as
`etb:` or `ability:`), and the pilot computes conditional `now:` tags for every decision
(`now:lethal`, `now:no_target`, `now:sweeper_favorable`, `now:wide_board`, `now:payoff_fuel`,
`now:empty_graveyard`, ...). 187 knowledge-base rules; the learner (re-run on 60 decks with
the new tags, duplicate lessons removed) uses them too. Benchmark: 12/12 with the tag brain.
Measured effect on full games is still small: noise on 3 decks, Krenko +0.11 and Talrand +0.15
turns slower with the tag brain on (goldfish).

**Card coverage (round 4).** Tier A 29.1% of commander-legal cards (35.5% popularity-weighted;
A or B 46.7% weighted). Most played cards: top 100 56% tier A / 85% A or B; top 500 46% / 66%;
top 1000 41% / 54%. Added: temporary effects and emblems, conditional effects and activation
restrictions, counts of graveyard/hand cards, power, life and devotion, proliferate, any-player
cast triggers, self cost reductions, token copies, modal triggers, impulse draw (exile and
play), combat restrictions, damage triggers.

**Look-ahead search and tuned ranker (round 5).** Why the tag brain barely helped (measured
with `brain_diag`): it changes 5-13% of decisions, mostly about cards the engine does not
model (whose effects it cannot execute), and goldfish runs reward casting unmodelled cards
(they cost nothing), while a determinized look-ahead pilot shows 0.2-1.0 turns of headroom.
- Search on close calls (`mtg run --search`, web option): when plays score close, each is played
  out on reshuffled futures. Kill turn, 100 paired games: Talrand -0.29, Krenko -0.34, Urza
  -0.29, Atraxa -0.21, Omnath -0.57 (borderline). About 20x slower than the fast pilot.
- Learned ranker from search-labelled decisions: a cross-deck model does not beat "no change"
  on held-out decks (refused). A per-deck ranker (`mtg run --tune`, about a minute) is kept only
  if it beats "no change" on held-out games of the same deck: Krenko -0.53 turns at fast-pilot
  speed; on Talrand, Urza, Atraxa and Omnath it fails the check and is not used.

**Card coverage (round 5).** Tier A 30.0% (36.0% popularity-weighted). Added: kicker, token
copies, modal triggers, impulse draw, delayed triggers, gain control, conditions on specific
objects, "can't be countered", target-only wrappers, permanent and until-your-next-turn pumps
and effects.

**Card coverage (round 6).** Tier A 34.4% (41.0% popularity-weighted), B 5.3% (12.5%).
Added: spell copies (copy target spell, "copy it" cast triggers), convoke, extort, aura
filters, mana of a type a land could produce, token and counter doublers (Doubling Season,
Hardened Scales), Panharmonicon, extra land plays, cast-with-flash, can't-cast limits, attack
taxes (Ghostly Prison), opponents' permanents entering tapped, doesn't-untap artifacts,
sacrifice-outlet mana (Ashnod's Altar), land mana boosts (Wild Growth, Mana Flare), reanimation
life loss, "untap up to N lands", filters whose alternatives have different properties.
Approximations added and labelled: channel-style ability cost reductions are ignored (the full
cost is paid); clone extras (Phyrexian Metamorph's artifact type) are not added; "untap up to
N" picks your lands by a fixed rule.

**Card coverage (round 7).** **Half of commander-legal cards are now playable:** tier A 42.1%
(45.5% popularity-weighted), B 7.9% (14.4%), so A+B = 50.0% (59.9% weighted). Forge's own engine
source (forge-game effect classes) is now the reference for script semantics, and Scryfall's API
for wording and rulings. Added: choice effects ("choose a card", "choose one", Fact or Fiction
piles, sacrifice all), generalized digs and searches (variable counts, any destination, library
positions, graveyard alternatives, casting from effects), morph, transform/flip, cost taxes,
graveyard replacements (Rest in Peace, Leylines incl. opening hand), protection from types,
fog-style prevention, cumulative upkeep, turn-history amounts (morbid, delirium, domain,
metalcraft, hellbent), Forge amount arithmetic, granted activated abilities, leaves-the-battlefield,
heroic, block, attack-alone and becomes-tapped triggers, exile until this leaves, Thoughtseize-style
discards, divided damage, X/any-number targets, energy, echo, unearth, alternative costs
(Force of Will, Fireblast, Daze), must-attack statics, "loses <keyword>". New labelled
approximations: fixed-rule choices (piles, which card is revealed/discarded/sacrificed, divided
damage), at most five targets for "X/any number of targets", keyword loss ignores timestamps.

**Downloads.** `mtg` without a command sets itself up and opens the browser; the release
workflow publishes ready-to-run zips (Windows, Mac, Linux) as the latest-build pre-release.

**Web UI.** `mtg serve` (local only, default 127.0.0.1:8080): runs list, rendered reports
with sortable tables, a replay viewer (turn list, events with the pilot's reasons, board panel,
search, j/k/n/p keys, markdown export, state-hash verification), and deck import with a
line-by-line resolution table, validation, fidelity report and a run form.

**Phases 6 and 8 not started** (search-based pilot and combo layer; differential testing against
Forge, plugin SDK, packaging).

## Test suite
`cargo test --release --workspace`: unit tests (mana solver incl. brute force with duplicate
sources, RNG, parsing, stats), 13 rules scenarios, 12 effect scenarios, Forge primitive, choice, zone, keyword and condition scenario suites,
fuzz and determinism tests, Forge translation and cross-check tests, goldfish and disruption
reproducibility, comparison-procedure validation, anomaly and optimizer guard tests. Full-pool
fuzz with Forge scripts: 1,500 games, 1.56 million actions, 0 invariant violations. CI workflow in `.github/workflows/ci.yml`.

## Known inaccuracies (read before trusting numbers)
- 43 of the fixture deck's 100 cards are not exact; 45% of its card plays are stubs, so its
  kill turn (median 12) understates the deck.
- Opponent presets are estimates. The mid preset's clock (5 damage a turn from turn 5) decides
  most disrupted games for slow decks; tune the presets before reading resilience numbers.
- Pods: every seat uses the same heuristic pilot, which does not hold up interaction or play
  politics. Reference decks are template lists, not tuned decks.
- Not implemented: a general replacement-effect framework (only specific replacements:
  damage, tokens, counters, enters tapped, can't be countered), layers 1-5, protection, ward,
  classes, transform, morph, dice. (Kicker, regeneration, sagas, flashback, overload,
  alternative costs, loyalty abilities, filter-land mana and opponent counterspells/blocks are
  implemented.)
- Approximations: "you may" effects are always taken; "any color" mana from spells uses the
  first commander color; scry keeps the original order of cards left on top; conditional
  enters-tapped lands always enter tapped; pain-land damage is modeled as life payment.
- The pilot is a greedy heuristic (no search). The benchmark suite has 9 positions only.
- The tag brain chooses when to play a stub card, but cannot execute its effect.
- Moxfield URL import is implemented but untested against the live site.
- Battlefield safety cap: 1,000 permanents (token explosions end the game as a reported draw).

## Next
1. Coverage: extend the Forge translator for the biggest gaps (conditional statics, counters-based
   properties, mana abilities with mana costs, modal triggers, planeswalker abilities,
   kicker/flashback), and add generated scenario tests from rulings.
2. Coverage, in current gap-report order: "choose a card" effects, reveal-and-sort
   (Fact or Fiction), cast-without-paying ("Play"), transform/set state, damage-dealt triggers
   with "that much", replacement effects inside temporary effects, variable target counts.
3. Phase 6: search-based pilot with determinization; combo and loop handling.
4. Differential testing against Forge; more benchmark positions.

## Blocked / needs owner
- Nothing blocked.
