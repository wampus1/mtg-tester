# ADR-012: Licensing — GPL-3.0

Status: accepted 2026-11-20 (owner decision).

Decision: the project is licensed GPL-3.0 (LICENSE). Attribution in NOTICE.

Reasons: the owner does not plan to publish the program, so GPL obligations (which apply on
distribution) cost nothing in practice, and GPL-3.0 lets us translate Forge's GPL-3.0 card
scripts, the largest available source of card behavior (risk R1).

Consequences:
- Forge scripts are translated by `mtg-engine::forge` (whitelist-based; unknown constructs stay
  inert). Each card uses whichever of our parser and the Forge translation reaches a better
  fidelity tier; where both are exact they are cross-checked and disagreements demote the card
  to tier B. Manifests record the script set (parser version + translator + Forge commit).
- If the project is ever shared, it must remain GPL-3.0 with source available.
- Scryfall terms and the WotC Fan Content Policy apply independently of this choice.

Options considered: MIT/Apache-2.0 (no Forge scripts; XMage ports only), no license (unclear
status once GPL scripts are mixed in).

Revisit if: the owner decides to distribute under other terms (would require removing
Forge-derived material).
