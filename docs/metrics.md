# Metric definitions (goldfish, v1)

All proportions carry 95% Wilson intervals; medians carry 95% percentile-bootstrap intervals
(1,000 resamples, seeded from the run seed). "Turn" means the deck's own turn number.

| Metric | Definition |
|---|---|
| kill_by_turn_t | Share of games where every passive opponent was eliminated by the end of turn t. |
| median_kill_turn | Median kill turn; games with no kill within the turn limit count as limit + 1 (censored, flagged in caveats). |
| mean_kill_turn_when_killed | Mean over games that killed only. |
| median_first_elimination_turn | Turn the first opponent was eliminated (censored). |
| commander_cast_by_turn_t | Share of games with the first commander cast by turn t. |
| mulligan_rate | Share of games with at least one mulligan (the free first mulligan counts). |
| land_drop_turn_t | Share of games reaching turn t in which a land was played on turn t. |
| mana_screw | Fewer than 3 lands on the battlefield at the start of turn 4's main phase. |
| color_screw | On some turn 2-5, a spell in hand could be paid with generic mana of the same amount but not with the colors available, and nothing else was castable. |
| mana_flood | 8+ lands and at most 1 card in hand at turn 7. |
| Mana available | Untapped mana units at the start of main phase 1 (pool + untapped sources). |
| Mana spent | Mana units produced by mana abilities to pay costs that turn (ritual mana not counted). |
| Card cast rate | Share of games where the card was cast or played at least once. |
| Card dead rate | Of games where the card was seen by turn 6, share where it was never cast. |
| Kill turn if cast by T4 / otherwise | Naive comparison, shown only with 20+ games per side; confounded (good games cast more cards). |

## Failure taxonomy v1
Applied to "slow" games (no kill, or a kill later than the run's median). First matching cause:
1. engine anomaly suspected: a safety cap was hit or the engine warned.
2. mana screw (definition above).
3. color screw (definition above).
4. no early plays: nothing cast on turns 1-3.
5. mana flood (definition above).
6. lost: the deck itself lost (decking, self-damage).
7. low damage output: none of the above. With passive opponents this usually means the deck's
   damage sources are stubbed or slow; check the Fidelity section.
