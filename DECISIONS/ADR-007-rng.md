# ADR-007: Named, seeded RNG streams

Status: accepted (Phase 1).

Each stream is a ChaCha8 generator seeded with
`splitmix64(master ^ splitmix64(fnv1a64(name)))`. Streams are created lazily and never
share state, so consuming one stream does not change any other.

Stream names: `seating`; `shuffle/p{N}`; reserved: `coin/p{N}`, `die/p{N}`, `random/p{N}`.
Pilots use their own generators seeded outside the engine and never touch engine streams.
Game seeds for batch runs are derived from the experiment seed set and the game index,
so game i of a run is reproducible on its own.

Shuffles use an explicit Fisher-Yates loop (not a library shuffle) to keep results stable
across dependency versions. Tests pin stream independence and the seed derivation.
