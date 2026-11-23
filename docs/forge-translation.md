# Forge translation checklist

Tools (run from the repo root):
- `scripts/cov.sh` — fast coverage (tier A/B counts and the change since the last run).
- `./target/iter/examples/gap_brief rank [N]` — reasons by cards they alone block, plus reason
  pairs (whole mechanics often show up as pairs: keyword + its trigger).
- `gap_brief show "<reason>" [K]` — samples with Oracle text and the Forge line, parameter
  frequencies, and the parameters the Forge Java effect class reads.
- `gap_brief whatif "<r1>" "<r2>" ...` — cards fully unlocked by solving a set of reasons.
  (Build once: `cargo build --profile iter -p mtg-sim --example gap_brief`.)
- `scripts/ex.sh "Card"...` — each line's status and blocking reason for the named cards.
  `FAIL_BT="<reason substring>"` prints a backtrace where that failure is raised;
  `DUMP_FX=1` prints every translated effect with the remembered-object state.
- Ironsmith (`../ironsmith` or `$MTG_IRONSMITH_HOME`): `gap_brief show` lists where Ironsmith's
  Rust engine implements the mechanic — the porting reference (same language, CR-annotated).
- Spec: `.cache/forge/repo/forge-game/src/main/java/forge/game/` (ability/effects/*Effect.java,
  card/CardFactoryUtil.java for keywords, card/CardProperty.java for Valid properties,
  ability/AbilityUtils.java for Defined/amounts, staticability/, replacement/, trigger/).
- Wording/rulings: local snapshot (Oracle text), `https://api.scryfall.com/cards/named?exact=`.

Verify: `cargo test --release` before commits; fuzz
(`FORGE=1 CHECK=1 ./target/release/examples/fuzz_stats .cache/snapshot.json.gz 1500`) before pushes.

## Adding an Effect
1. `script.rs`: variant in `Effect`; `describe()` arm; `offset_targets()` if it holds target
   indices, player refs or nested effect lists.
2. `effects.rs`: `exec()` arm; `collect_tokens()` if it nests effects that may create tokens.
3. `forge.rs` `effects_inner`: API arm (put guarded arms before the generic one), `allow!(...)`
   only for params that are honored; `fail("...")` otherwise; `self.notes.push(...)` for any
   fixed-rule choice or simplification (tier B).
4. `heuristic.rs` `target_harmful` for harmful targeted effects; `tagspec.rs` tags if useful.
5. Remembered objects: set `r.previous` in exec; the translator's `self.remembered` is set in
   the tail of `effects_inner` (add the API's Remember* params there).

## Adding a TriggerEvent
`script.rs` variant; `tagbrain.rs` exhaustive match; `forge.rs` `trigger_event` arm and the
trigger param allow-list in the `"T"` branch; fire it via `scan_triggers(_ctx)` from the event
site (set `event_object_ctx` / `event_amount_ctx` for "that card"/"that much").
Triggered-card references map in `Tx::obj` via `self_trigger`, `cast_trigger`, `block_trigger`.

## Adding a StaticDef
`behavior.rs` variant; add to the no-op list in `layers.rs` (`StaticDef::NoMaxHandSize | ...`);
read it where it matters (usually iterate `static_sources()`); translate in `static_line`
(new Modes must come before the catch-all `m if m != "Continuous" && m != "ReduceCost"`); use
`set_static_note()` for approximations.

## Conditions / amounts / selectors
`Condition` + `condition_holds` (layers.rs) + `condition()` (forge.rs). `Amount` + `amount()` /
`eval_amount()` (effects.rs) + `svar_amount`/`Tx::amount` (forge.rs). `Selector` field (serde
default) + all three matchers in effects.rs (`matches`, `matches_base`, `matches_card_face`) +
property in `valid_inner` and the known-property list in `valid`.

## Gotchas
- Python patch scripts: assert the anchor exists; code moves between batches.
- New params on trigger lines must be added to the `"T"` branch `known_or_fail` list.
- Early `return Some(out)` in an API arm skips the shared tail (conditions, Unless, multi
  targets, remembered); fail on condition params or handle them.
- Tests: only Bear/Forest/Island/Human/Goblin subtypes exist in `fdef` worlds; costs must be
  payable by the lands you give; register added objects with `starting_cards += 1`.
