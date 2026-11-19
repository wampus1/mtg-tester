# ADR-005: State representation and snapshots

Status: accepted (Phase 1).

- `GameState` is a plain owned struct; snapshots are `Clone` (deep copy) and JSON
  (`snapshot()` / `restore()`); `state_hash()` = SHA-256 of the JSON snapshot.
- Objects live in a `BTreeMap<ObjectId, GameObject>`; zones are ordered `Vec<ObjectId>`.
  All iteration is ordered (no `HashMap` in the engine), which is required for determinism.
- A card that changes zones becomes a new object with a new id (rule 400.7).
- Card definitions are shared through `Arc<Vec<CardDef>>` and are not serialized; a
  snapshot records the oracle ids it needs and `restore` checks them.
- Events are not part of the snapshot (they are an output stream).

Revisit (Phase 6, search): if cloning cost dominates search, move hot collections to
persistent structures (`im`) or arena + copy-on-write, and replace the JSON hash
with an incremental Zobrist-style hash.
