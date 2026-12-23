# Best-move stability and clock allocation (#141)

The question is when to start another iteration. Three engines combine evidence
from the root move, the distribution of search work and the evaluation.

| Engine and source | Best-move stability | Node share | Score drops |
| --- | --- | --- | --- |
| [Ethereal](https://github.com/AndyGrant/Ethereal/blob/0e47e9b67f345c75eb965d9fb3e2493b6a11d09a/src/timeman.c#L82-L113) | From depth four, each consecutive agreement takes four percentage points off 120%, down to 80%. | More work outside the best move raises the factor, with a 50% floor. | Compares against three depths ago and clamps the multiplier to 75–125%. |
| [Viridithas](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/timemgmt.rs#L400-L490) | Each completed depth updates a streak. The factors fall from 2.50 to 1.20, 0.90, 0.80 and finally 0.75. | A linear discount rewards a large best-move subtree. | Up to two aspiration fail-lows earn extra time that survives the completed depth. |
| [Stockfish](https://github.com/official-stockfish/Stockfish/blob/2f24354ca86b97ebfad8914584080d611c80e1c5/src/search.cpp#L607-L637) | Combines depth since the last change with a decaying count of changes across threads. | A large fraction of effort on the leader reduces time through bounded interpolation. | A bounded factor compares the current score with a previous average and a recent iteration. |

## First experiment

Use Ethereal's modest 80–120% envelope to isolate stability while leaving
node share and score drops for #142 and #143. Use the shorter four-agreement
horizon suggested by Viridithas so even a search that finishes only five
iterations can reach the floor. These are starting values for testing.

The first completed depth supplies a move and keeps the original budget.
From the second, use `max(floor, change - step × agreements)` per cent of the
original soft time, capped at the original hard time. A change resets the
count. The defaults give 120%, 110%, 100%, 90%, then 80%. Two agreements
still give the original budget, so a shallow repeat alone cannot cut time.
This avoids a separate minimum depth. Only completed iterations count.

| Group T parameter | Default | Range | SPSA step |
| --- | ---: | ---: | ---: |
| STABILITY_CHANGE_PERCENT | 120 | 105–150 | 3 |
| STABILITY_STEP_PERCENT | 10 | 5–20 | 1 |
| STABILITY_FLOOR_PERCENT | 80 | 60–95 | 3 |

The ranges keep a change above neutral and the floor below neutral even
when tuned independently. The slope stays positive. Steps for the endpoints
match the existing clock ceiling step, with finer control of the slope since
its effect accumulates across agreements. The hard time already accounts for
the clock ceiling. Explicit movetime stays fixed. Bench has no clock, so the
maintainer still needs STC and LTC SPRTs against main before merge.

## Score drop (#143)

Use the stability-only baseline from #141 (`c161b42`). Stability passed
[STC](https://plyforge.quickmind.co.uk/tests/14) and
[LTC non-regression](https://plyforge.quickmind.co.uk/tests/15).
The node-share experiment (#142) failed to demonstrate an STC gain in
[5,004 games](https://plyforge.quickmind.co.uk/tests/16) and stopped before
LTC. Leave node share out of this comparison.

Compare consecutive completed root scores, even when the best move changes.
This tests whether a sudden deterioration alone warrants another iteration.
Using exact scores avoids counting aspiration retries. Skip pairs containing
mate. Start at depth four, the current aspiration onset, with an independent
threshold so tuning aspiration cannot change this rule.

Ignore the first 15 cp of a drop, close to the initial 17 cp aspiration
window. Increase the bonus linearly to 25% at one pawn, borrowing Ethereal's
upper bound. Round down to whole percentages. These are starting hypotheses.
Apply the bonus once to the stability-adjusted original budget before the
hard cap. A settled move with a 1,000 ms budget goes from 800 to 1,000 ms
after a 100 cp drop and back to 800 ms if the next score holds.

| Group T parameter | Default | Range | SPSA step |
| --- | ---: | ---: | ---: |
| SCORE_DROP_MIN_DEPTH | 4 | 2–8 | 0.5 |
| SCORE_DROP_DEAD_ZONE_CP | 15 | 0–40 | 2 |
| SCORE_DROP_FULL_CP | 100 | 50–200 | 5 |
| SCORE_DROP_MAX_BONUS_PERCENT | 25 | 5–50 | 2 |

The two centipawn ranges stay disjoint so every tuning combination has a
positive slope denominator. Measure this change against #141 at STC and LTC.
