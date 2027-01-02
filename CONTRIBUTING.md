# Contributing

Mudskipper changes are tested by playing games, not just by running tests. Every change
either proves an Elo gain (or no loss) with an **SPRT**, or proves it doesn't change search
at all by keeping the **Bench signature**. The commit history records which, so it doubles
as the testing record. The terms in bold are defined in [GLOSSARY.md](GLOSSARY.md).

## Workflow

1. **One branch per change.** Branch from `main` and keep the change to one idea, so that
   one SPRT measures one thing.
2. **Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test`.**
3. **Run Bench** on a release build and note the node count:

   ```sh
   cargo run --release -- bench
   ```

   The final line is `<nodes> nodes <nps> nps`. The node count is the **Bench signature**.
   `bench <depth>` searches to a different depth for quicker or deeper checks, but the
   signature always uses the default depth.
4. **Run an SPRT on Plyforge** against `main` (see [SPRT setup](#sprt-setup)), unless the
   change is a [No functional change](#no-functional-change). Push the branch first:
   Plyforge builds from GitHub.
5. **Squash-merge** into `main` with the commit message described below. Only changes
   that pass their SPRT are merged.

## Commit message format

The squash-merge commit has a short summary line, then the SPRT summary, then the
`Bench:` line as the last line. The SPRT summary is the text Plyforge's Copy button gives
on the test's page. Write its first line as `Passed STC:` or `Passed LTC:` and keep the
rest as it is:

```text
Use gen3-512-mixed and widen the hidden layer to 512

Passed STC:
LLR: 2.99 (-2.94, 2.94) <0.00, 10.00> nElo
Elo: 48.95 [29.59, 68.59] (95%) LOS: 100.0%
Total: 490 W: 158 L: 88 D: 244
Ptnml(0-2): 3, 38, 104, 86, 14
nElo: 83.77 ± 32.1 (95%)
TC: 8+0.08 Threads: 1 Hash: 16
https://plyforge.quickmind.co.uk/tests/33

Bench: 3697163
```

- **LLR**: the final log-likelihood ratio, the acceptance bounds it crossed, and the
  bounds `<elo0, elo1>` tested, in normalized Elo.
- **Elo**: the measured Elo difference with its 95% confidence interval, and the
  likelihood that the new version is stronger (LOS).
- **Total**: games played, with wins, losses and draws for the new version.
- **Ptnml**: game pairs by the new version's score in the pair, from 0 to 2 in steps of ½.
- **nElo**: the difference in normalized Elo and its 95% error.
- **TC**: the time control, threads and hash.
- **Bench**: the node count from `bench`, written exactly as `Bench: <nodes>`.

Commits from before SPRTs moved to Plyforge have the summary in OpenBench's layout, and
the oldest ones have no pentanomial line.

A change that needed both STC and LTC lists both SPRT summaries, STC first.

CI builds the head commit, runs `bench` on Linux and Windows, and fails if the node count
differs from the last `Bench:` line of the head commit message, or if there is no such
line. The failure message shows the expected and actual counts. On a pull request, the
`Bench:` line belongs in the branch's head commit; the same line goes in the squash
commit.

## No functional change

A **No functional change** commit leaves the **Bench signature** identical: refactors,
documentation, tests, tooling, or speedups that search exactly the same tree. It needs no
SPRT. Its message says so in place of the SPRT summary:

```text
Split move ordering into its own module

No functional change

Bench: 19654115
```

The CI check verifies the claim: if the node count changed, the commit changed the search,
and it needs an SPRT. A pure speedup that keeps the signature may still be worth a
non-regression SPRT to confirm the speed gain.

Some changes alter the signature without being meant to change playing strength, such as
editing the Bench positions or the default depth. These are rare; say why in the message
and give the new `Bench:` line.

## Plyforge

SPRTs and **SPSA** tunes run on [Plyforge](https://plyforge.quickmind.co.uk), a
self-hosted testing framework. Workers build each version from GitHub and play the games.
A worker needs git, `make` and Rust from rustup, which installs the toolchain that
`rust-toolchain.toml` names.

### Build profiles

Mudskipper is one engine on Plyforge. Its build profiles choose what is built, because an
SPRT tests the release build and a tune needs the **Tune build**, which is slightly
slower:

| Profile | Build directory | Make variables | Used for |
|---|---|---|---|
| `avx2` (default) | `.` | `CPU=x86-64-v3` | SPRTs |
| `tune` | `openbench/tune` | none | SPSA |

- **Build**: a worker runs `make -j EXE=<name>` in the build directory. The makefile in
  `openbench/tune` runs the root Makefile with the `tune` feature and `CPU=native`. Both
  profiles fetch the network named in `network.txt`, as every other build does. The
  `openbench/` directory keeps its name because Plyforge builds engines the way OpenBench
  does.
- **CPU flags**: `avx2` needs a worker with AVX2, BMI, BMI2 and FMA.
- **Bench check**: Plyforge reads each side's Bench from the last `Bench: <nodes>` line of
  its commit message, and a worker plays only if its build's `bench` matches. A branch
  under test therefore needs a correct `Bench:` line.
- **Reference NPS**: workers scale each time control by the engine's reference nps over
  the nps they measure, so that a slower machine gets more time.

### Opening book

Games start from the `UHO_Lichess_4852_v1.epd` book from the
[official-stockfish/books](https://github.com/official-stockfish/books) repository
(distributed there zipped). UHO (Unbalanced Human Openings) positions are standard-chess
openings chosen so that one side has a clear edge, which makes games more decisive than
balanced openings and each game more informative, while staying close to real play. If the
Plyforge instance doesn't list the book, upload it on the Books page with the Standard
variant; the FRC variant would play **Chess960**.
Every opening is played twice, once with each colour.

### Adjudication

Every SPRT and tune ends games early with the same settings:

- **Resign**: 3 moves at 600 centipawns, two-sided. A game is adjudicated a win once both
  engines have scored it at 600 centipawns or more for the same side for 3 moves.
- **Draw**: from move 40, 8 moves at 10 centipawns. A game is adjudicated a draw once both
  scores stay within 10 centipawns of zero for 8 moves.
- **Syzygy**: none. Mudskipper doesn't probe tablebases, and games aren't adjudicated by
  them.

## SPRT setup

### Time controls

- **STC**: 8+0.08 (8 seconds per game plus 0.08 seconds per move). Every functional change
  runs it.
- **LTC**: 40+0.4. Changes whose benefit should grow with depth, such as pruning and
  reductions, run it after passing STC.

By default both use `Threads=1` and `Hash=16`.

### Multi-threaded tests

Use more than one thread when measuring the gain from extra workers or testing changes
to how workers share the transposition table, count nodes or stop. Keep `Hash` equal on
both sides. At STC, allow about 16 MB per thread on the side with more threads. For
example, when testing four threads against one, set `Hash=64` on both sides.

### Bounds

Bounds are in normalized Elo, with `alpha=0.05` and `beta=0.05`:

| Kind of change | STC | LTC |
|---|---|---|
| Gainer: should gain Elo | `[0.00, 10.00]` | `[0.00, 10.00]` |
| Small gain: re-tune of **Search parameters** that were tuned before | `[-1.50, 4.50]` | `[-1.50, 4.50]` |
| Non-regression: simplification, or a needed change that must not lose | `[-10.00, 0.00]` | `[-10.00, 0.00]` |

The number of games grows with the square of 1 / (elo1 − elo0). The gainer and
non-regression bounds are 10 apart, so that a test finishes in about 7,000 games when the
true difference is at either bound. The cost is that a gainer worth only a few normalized
Elo usually fails.

A re-tune is usually worth only that much, so it uses the small gain bounds. They are 6
apart and need about 2.8 times as many games: about 18,000 when the true difference is at
either bound, and about 29,000 on average when it is halfway between them. A pass means
that the change is very unlikely to lose more than 1.5 normalized Elo. It doesn't prove a
gain, since a change worth nothing passes about one time in five. That is acceptable for
new values of existing parameters, which add no code, but not for a change that does.

Choose the bounds before the test starts. Don't try other bounds after a test fails, since
each further attempt raises the chance of a false pass.

### Creating the test

Create an SPRT on Plyforge from the preset for its bounds and time control: STC or LTC
Gainer, Small Gain, or Non-Regression. Set the Dev revision to the PR branch and leave the
rest at its defaults, which should show:

| Setting | Value |
|---|---|
| Base revision | `main` |
| Build profile, both sides | `avx2` |
| Network, both sides | none, so that each side builds with its own `network.txt` |
| Threads, Hash | 1, 16 |
| Time control | `8+0.08` (STC) or `40+0.4` (LTC) |
| Elo0, Elo1 | from the table above, in normalized Elo |
| α, β | 0.05, 0.05 |
| Book | `UHO_Lichess_4852_v1` |
| Resign, draw and Syzygy | as in [Adjudication](#adjudication) |

When the test ends, copy its summary into the commit message. Don't force-push the branch
while its test is running: a worker that still has to build the tested commit may no
longer find it.

### Without Plyforge

An SPRT can also run locally with [fastchess](https://github.com/Disservin/fastchess).
Build both engines with `target-cpu=native` as described in the README's
[Building for SPRT](README.md#building-for-sprt) section, and use the same time controls,
bounds, book and adjudication:

```sh
fastchess \
  -engine cmd=./mudskipper-dev name=dev \
  -engine cmd=./mudskipper-main name=main \
  -each proto=uci tc=8+0.08 option.Threads=1 option.Hash=16 \
  -openings file=UHO_Lichess_4852_v1.epd format=epd order=random \
  -resign movecount=3 score=600 twosided=true \
  -draw movenumber=40 movecount=8 score=10 \
  -games 2 -repeat -rounds 50000 \
  -concurrency 8 \
  -sprt elo0=0 elo1=10 alpha=0.05 beta=0.05 model=normalized \
  -recover \
  -pgnout file=sprt.pgn
```

For LTC, change `tc=8+0.08` to `tc=40+0.4`. For non-regression, use `elo0=-10 elo1=0`,
and for a small gain `elo0=-1.5 elo1=4.5`. Set `-concurrency` to the number of physical
cores, leaving one free. Write the result in the commit message in the same form.

## SPSA tuning

**Search parameters** are tuned in groups with **SPSA** on Plyforge, using the `tune`
build profile (see [Build profiles](#build-profiles)), then the tuned set goes through an
SPRT as one change. SPSA finds values but proves nothing, so a tuned set is
never merged without its SPRT. A run starts straight from `main` or a PR branch; no
tuning branch is needed.

### Groups

Each **Search parameter** has one home group, and a run normally tunes one group. Choose
groups by three rules:

- Tune together the parameters that interact, so that SPSA can trade one against another.
- Keep apart the ones that could spoil a run (whole-number thresholds) or that don't touch
  the search (time management).
- Keep each run to about 20 parameters.

| Group | Search parameters | Purpose and when to run |
|---|---|---|
| A: evaluation margins | `RFP_MARGIN`, `FP_BASE_MARGIN`, `FP_DEPTH_MARGIN`, `SEE_PRUNING_DEPTH_MARGIN`, `ASPIRATION_DELTA` | Margins measured in evaluation units. Tuned in #84, which also held `SEE_PRUNING_HISTORY_DIVISOR`, now in C, again in #107 after reverse futility pruning gained its improving term and TT score (SPSA run 17), in #160 for `gen3-512-mixed`, and in #176 for `gen4-512-mixed` ([SPSA run 48](https://plyforge.quickmind.co.uk/tests/48)). Re-run after each new **Network**. |
| B: reductions and ordering | `QUIET_LMR_BASE`, `QUIET_LMR_DIVISOR`, `NOISY_LMR_BASE`, `NOISY_LMR_DIVISOR`, `VICTIM_WEIGHT`, `PROMOTION_DIVISOR` | The shape of the reduction tables and noisy move ordering. Tuned in #97, which also held the shared history bonus parameters that #98 split into group C, and `HISTORY_DIVISOR`, now in C. Re-tuned in #178 for `gen4-512-mixed` ([SPSA run 51](https://plyforge.quickmind.co.uk/tests/51)). Re-run after a change to how late moves are reduced or noisy moves are ordered. |
| C: history shape | `QUIET_BONUS_PER_PLY`, `QUIET_BONUS_OFFSET`, `QUIET_MAX_BONUS`, `QUIET_MALUS_PER_PLY`, `QUIET_MALUS_OFFSET`, `QUIET_MAX_MALUS`, `NOISY_BONUS_PER_PLY`, `NOISY_BONUS_OFFSET`, `NOISY_MAX_BONUS`, `NOISY_MALUS_PER_PLY`, `NOISY_MALUS_OFFSET`, `NOISY_MAX_MALUS`, `HISTORY_DIVISOR`, `SEE_PRUNING_HISTORY_DIVISOR`, `NMP_BASE_REDUCTION`, `NMP_DEPTH_REDUCTION`, `LMP_BASE_MOVES`, `LMP_DEPTH_MOVES` | How history is built and how much it counts. Tuned once after #98 and #92 (SPSA run 9). The two divisors belong here because both divide history, and once bonus and malus differ the typical history values move. The null-move reduction and late move pruning count terms, rewritten in finer units by #92, share the group rather than wait for one of their own. Re-run after a change to how history is updated or used. |
| D: integer thresholds | `RFP_MAX_DEPTH`, `FP_MAX_DEPTH`, `LMP_MAX_DEPTH`, `NMP_MIN_DEPTH`, `LMR_MIN_DEPTH`, `IIR_MIN_DEPTH`, `ASPIRATION_MIN_DEPTH`, `LMR_FULL_DEPTH_MOVES` | Depth limits and a move count, compared against whole numbers. Alone, at C_end 0.5 (the smallest C Plyforge uses for an integer, not 1/20 of the range), so that a parameter that swings spoils only its own run. Tuned after C in #108. |
| T: time management | `DEFAULT_MOVES_TO_GO`, `INCREMENT_PERCENT`, `OVERRUN_PERCENT`, `CEILING_PERCENT`, `STABILITY_CHANGE_PERCENT`, `STABILITY_STEP_PERCENT`, `STABILITY_FLOOR_PERCENT` | Clock allocation (#99) and [best-move stability](docs/research/best-move-stability.md) (#141). Re-tuned together in #144. Tune separately. Check both STC and LTC even with an unchanged **Bench signature**. |
| Joint polish (optional) | every parameter in A, B and C | Once each of those groups has been tuned, one run from the tuned values to catch interactions between groups. Larger than the 20-parameter rule allows, which is why it's optional. |

A new **Search parameter** gets its home group in this table in the PR that adds it. A
re-tune that mixes groups, such as one parameter folded into another group's run, names
its parameters in its own issue.

### Parameters input

The **Tune build** prints the input for Plyforge's Parameters field from its parameter
table, one line per **Search parameter**:

```sh
make -C openbench/tune EXE=mudskipper-tune
./openbench/tune/mudskipper-tune spsa
```

```text
RFP_MARGIN, int, 37, 20, 160, 7, 0.002
FP_BASE_MARGIN, int, 91, 20, 250, 12, 0.002
...
```

Each line is `name, int, value, min, max, C_end, R_end`. Paste the lines for the group
being tuned, exactly the parameters [Groups](#groups) lists for it, into the Parameters
field. A missed or extra line quietly changes what the run tunes. Group D uses
C_end 0.5 for every threshold. For the other groups, C_end is about
1/20 of each parameter's range, so that each perturbation is worth a few Elo; R_end is
0.002 for every parameter.

### Hyperparameters

Use these for every run:

| Setting | Value |
|---|---|
| α (alpha) | 0.602 |
| γ (gamma) | 0.101 |
| A-ratio | 0.1 |
| R_end | 0.002 (printed by `spsa`) |
| Pairs per Perturbation | 8 (automatic) |
| Iterations | 24,000 |

Plyforge counts one iteration per game pair, so 24,000 iterations are 3,000 parameter
updates of 8 pairs, or 48,000 games. OpenBench, which ran the earlier tunes, counted the
same run as 3,000 iterations of 8 pairs.

### The run

- **Time control**: STC, 8+0.08, with `Threads=1` and `Hash=16`, the UHO
  [opening book](#opening-book) and the [adjudication](#adjudication) settings, as for
  SPRTs, so that a tune plays under the conditions its SPRT will.
- **Length**: 48,000 games, which took about 6 hours for group A in #160.
- **Stopping early**: only when no parameter has moved after about 5,000 games. Then the
  run is useless as set up: raise the C_end of the parameters that stayed put and start
  again. A run that is merely slow is left to finish.

### Tracking the run

Plyforge records every parameter update, so nothing has to run alongside the tune. The
test's page shows a table of current values and a chart of how each parameter moved, which
is how you tell a converged parameter from one still drifting.

The chart plots (value − start) / c, where c is C_end × iterations^γ. In a run of 24,000
iterations, half a C_end is therefore about 0.18 on the chart.

When the tune is done, compare each parameter's final value with its value at iteration
18,000, where the last quarter starts. One that moved by more than about half a C_end
hadn't settled when the run ended. The exact values are in the test's history, at
`/api/v1/tests/<id>/history` on the instance. Attach a screenshot of the chart to the PR
with the final values.

`openbench/tune/plot_spsa.py` plots only the logs of the earlier tunes that ran on
OpenBench.

### When a parameter ends at a bound

A parameter that ends a run at its min or max may have a better value outside the range.
Widen its range in the parameter table, keeping C_end at about 1/20 of the new range, and
tune the group again from the tuned values. Don't narrow a range to hold a parameter back:
clipping at a bound hides which way the parameter wants to move. R_end, not the range,
limits how far it moves.

### Baking in the results

1. Round the final values and write them into the parameter table as the new defaults,
   in one PR for the group.
2. Bump the patch version in `Cargo.toml`.
3. Run Bench and put the new `Bench:` line in the commit message.
4. Run an SPRT at STC (8+0.08), then at LTC (40+0.4), and put both summaries in the commit
   message. A re-tune uses the small gain bounds, `[-1.50, 4.50]`. A group's first tune
   uses the gainer bounds, `[0.00, 10.00]`. See [Bounds](#bounds).

### When the gain is too small to pass

If the tuned set fails its SPRT, don't test it again with other bounds. Keep the branch,
fold its values into the next group's tune, and SPRT the combined set, whose gain is large
enough to measure.
