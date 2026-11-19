# Architecture

```
deck text / URL ──> mtg-cards (Card Data Service)
                     Scryfall snapshot, name resolution, import, validation, tags
                          │ resolved Deck
                          ▼
                    mtg-engine::behavior (Card Behavior Pipeline)
                     oracle text ──parser v1──> DSL script (CardDef) + fidelity tier
                          │ Arc<Vec<CardDef>>
                          ▼
   mtg-sim::manifest (Orchestrator) ── seeds ──> N × GameState (mtg-engine rules engine)
                          │                          ▲ legal_actions / apply / view_for
                          │                          │
                          │                    Pilot (heuristic-1 reads PlanProfile)
                          ▼
              per-game summaries + event streams
                          ▼
         mtg-sim::metrics / fidelity / report ──> report.md, results.json, games.jsonl.gz
```

## Engine API (mtg-engine)
- `GameState::new(config, defs, setups)` — new_game; seeds come from `config.seed`.
- `legal_actions()` — all legal actions for the pending decision (`Pending`), including sub-choices
  (targets, modes, X, attackers one at a time, blockers, damage assignment, picks).
- `apply(action)` / `apply_unchecked(player, action)` — apply and run to the next decision.
- `view_for(player)` — information-set view (opponents' hands and library order hidden).
- `snapshot()` / `restore(json, defs)` / `state_hash()`; `explain(object)`.
- Events: `events::Event {seq, turn, step, type, ...}` serialized as tagged JSON.

Determinism: no hash maps in the engine, named RNG streams (ADR-007), games are independent so
parallel runs give identical per-game results (tested).

Not yet implemented (designed for): replacement-effect framework, layers 1-5 and dependency
ordering, priority interaction by opponents, determinization for search, loop shortcuts.
