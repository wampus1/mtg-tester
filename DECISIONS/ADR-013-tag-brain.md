# ADR-013: Tag brain as secondary play intelligence

Status: accepted (2026-11-20)

## Context
The heuristic pilot only scores plays well for cards whose effects it can see in the engine
script. For stub (tier C/X) cards it has nothing but mana value, so it plays them at random
times. The owner asked for a secondary system that "reads" cards through descriptive tags and a
large body of play knowledge, assisting the primary pilot and taking over when the primary has
no good idea.

## Decision
- Play tags per card from four sources: role tags, script facts, Forge AI hints (`forge:` prefix)
  and keyword sniffing of rules text the engine cannot execute. No card names appear in rules.
- Knowledge: hand-written situational rules (`data/play-knowledge.json`, kept as a generator
  script for reviewability) plus rules learned by counterfactual rollouts (`mtg learn`): at a
  sampled decision, play each candidate, finish the game with the same random streams, and
  record the kill-turn change per tag and turn bucket. Learned rules need at least 40 samples
  and are clamped to ±6.
- Blending: understanding u is 0.9 for tier A, 0.65 for tier B, 0.25 for tier C.
  - For understood cards (u ≥ 0.5): final = primary + 2·brain·((1−u) + assist·u).
  - Otherwise: final = primary·(0.5+0.5u) + 2·brain·((1−u) + assist·u), and a brain-led play
    scoring under 4 is skipped.
  - Primary scores of understood cards are not rescaled. Rescaling by tier reordered equal
    options and cost kill-turn accuracy.
- Determinism: the knowledge base fingerprint is part of the pilot version stored in manifests.
  Replays warn when it differs.

## Consequences
- Every brain-influenced decision names its rules in the log.
- The brain cannot make a stub do anything. Its value shows only in decision timing until stub
  effects are approximated (a possible opt-in mode).
- Learned rules reflect goldfish speed. They penalize sweepers and symmetric effects, which is
  right for goldfish but would be wrong against real opponents. Learning against scripted
  opponents is future work.
