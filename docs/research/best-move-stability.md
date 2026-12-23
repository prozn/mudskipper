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

## Second experiment (#142)

Use bounded linear interpolation, following the node-share examples above.
Count all nodes below each distinct root move across this search, including
aspiration retries and re-searches. Exclude root visits because they belong
to no move. Read the current leader's share only at a completed depth.
Depth one already has a node share, but no stability comparison yet.

Start the discount when one move takes more work than all alternatives
combined. Increase it linearly from zero at 50% share to 20% at 100% share.
This matches the size of the stability discount at its floor. Apply both
factors to the original budget before the hard cap. For example, at 75%
share a settled move gets 720 ms instead of 800 ms per second of soft time.

| Group T parameter | Default | Range | SPSA step |
| --- | ---: | ---: | ---: |
| NODE_SHARE_START_PERCENT | 50 | 25–75 | 3 |
| NODE_SHARE_DISCOUNT_PERCENT | 20 | 5–40 | 2 |

These are starting values. Measure the incremental change at STC and LTC
against the stability-only build from #141. If its outcome changes the
baseline, repeat the comparison against the accepted build.
