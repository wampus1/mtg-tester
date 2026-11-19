# ADR-002: Rust for the core; Python bindings and TypeScript UI later

Status: accepted (Phase 0).

Options: Rust, Go, C++ (spec), Java/Kotlin (to share an ecosystem with Forge/XMage).

Choice: Rust (stable toolchain 1.97). Reasons: memory safety without GC pauses,
cheap cloning for snapshots, `serde` for JSON state and logs, `rayon` for parallel batches,
and a C-ABI/PyO3 path for Python analytics later.

Workspace layout:
- `mtg-cards`: card data service (Scryfall ingest, model, import, validation, tags)
- `mtg-engine`: rules engine (no I/O)
- `mtg-sim`: pilots, runner, fidelity, metrics, orchestrator
- `mtg-cli`: the `mtg` binary

Revisit if: Python-side analytics need tighter coupling than JSON/Parquet files give,
or contributors strongly prefer another language for card scripts (scripts are data, so this is unlikely to matter).
