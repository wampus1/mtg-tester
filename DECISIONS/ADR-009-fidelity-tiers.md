# ADR-009: Fidelity tiers

Status: accepted (Phase 1, refined in Phase 2).

The compiler classifies every rules line of every face as implemented, approximated
(with a written note) or inert. A card's tier is the worst of its lines:

- **A (exact)**: every line maps to engine primitives that have their own tests
  (keywords, mana abilities, enters-tapped, equipment/aura/anthem statics, ...). Vanilla
  cards and basic lands are A. A card-specific test is not required for primitive-only
  cards. Cards using composite scripts (Phase 2+) also need a generated scenario test.
- **B (approximate)**: a declared simplification, for example "pain land damage is modeled as
  paying life", "conditional enters-tapped always enters tapped", or "split card: only
  the left half can be cast".
- **C (stub)**: at least one line is inert. The card can still be cast or played for its cost and
  enters with its body; the parsed lines still work. Reports show which lines are inert.
- **X (unsupported)**: the engine cannot represent the card (non-traditional card types),
  or the name is unresolved.

Every report shows the tiers both by card count and weighted by plays (how often the card was
actually cast or played), and flags cards whose approximation could change conclusions
(sensitivity: high for the commander and for cards tagged ramp/draw/tutor/win-con/combo/cost reducer/token maker).
