# Mudskipper

A UCI chess engine. This glossary fixes the vocabulary used across code, issues, commits and test reports.

## Testing and measurement

**SPRT**:
A sequential probability ratio test run as engine-vs-engine games to decide whether a change gains Elo, within chosen error bounds. Run manually, outside this repo.
_Avoid_: Elo test, match

**SPSA**:
Tuning a set of **Search parameters** together by playing games between copies of the engine with the parameters nudged randomly up and down, and moving each parameter towards the side that scored better. It finds values but proves nothing: a tuned set still needs an **SPRT**.
_Avoid_: Tuner (for the method), auto-tuning

**Search parameter**:
A search constant exposed to **SPSA**, with a default, a range it may move within, and a step size.
_Avoid_: Tunable, knob, config value

**Tune build**:
A build of the engine that lets **SPSA** set each **Search parameter** while it plays. Every other build fixes them at their defaults, and with the defaults the tune build has the same **Bench signature**.
_Avoid_: Tuning branch (for the build itself), SPSA build

**Bench**:
A fixed, deterministic search over a fixed set of positions whose total node count identifies the engine's search behaviour.
_Avoid_: Benchmark (ambiguous with micro-benchmarks), speedtest

**Bench signature**:
The node count reported by **Bench**, recorded in each commit message as `Bench: <nodes>`. A change that leaves it unchanged is functionally identical.
_Avoid_: Node signature, bench hash

**No functional change**:
A change that leaves the **Bench signature** identical, declared as such in its commit message and verified by CI. It needs no **SPRT**.
_Avoid_: Refactor (as a claim of equivalence), NFC

**Perft**:
A count of leaf nodes in the full legal-move tree from a position to a given depth, used to verify move generation.
_Avoid_: Move count test

## Chess

**Chess960**:
The variant in which the back-rank pieces start in shuffled positions; the engine treats standard chess as one Chess960 starting position.
_Avoid_: Fischer Random, FRC (in code)

**DFRC**:
Double Fischer Random Chess: Chess960 where White and Black have independently shuffled back ranks.

**X-FEN**:
A FEN castling notation that writes `KQkq` for the outermost rook on each side of the king and the rook's file (`A`-`H`, `a`-`h`) for any other rook. Standard positions print as standard FEN; `Board::to_fen` uses it.

**Shredder-FEN**:
A FEN castling notation that always writes the rook's file, such as `HAha` for the standard start position. `d` prints it when `UCI_Chess960` is on.

**Game**:
The current position together with the Zobrist keys of the positions played before it, which **Repetition** detection needs. `ucinewgame` resets it to the start position; `position` replaces it.
_Avoid_: Position (when the history is meant too)

**Repetition**:
A position recurring in a game with the same Zobrist key: same placement, side to move and castling rights, and the same en passant file when a pawn stands beside the pawn that just double-pushed (pins are ignored). Positions before the last capture or pawn move are never compared. `KeyHistory::repetitions` counts earlier occurrences, so a count of 2 is a threefold repetition.
_Avoid_: Draw by repetition (when only one recurrence is meant)

## Evaluation

**Network**:
The trained NNUE weights that evaluate a position for the side to move. Published outside this repo and chosen when the engine is built.
_Avoid_: Net (in prose), NNUE (for the weights themselves), model

**Accumulator**:
The **Network**'s first-layer sums for one position, one set from each side's perspective, updated as each move is made instead of recomputed.

**Datagen**:
Producing **Training data** by having the engine play games against itself.
_Avoid_: Self-play (for the whole process)

**Training data**:
Positions from **Datagen** games, each paired with the search's score and the game's result, which a **Network** learns from.
_Avoid_: Dataset (ambiguous), FENs

**Generation**:
One round of **Datagen** and training that produces a new **Network**. Generation 1 learns from games played with PeSTO; each later generation learns from games played with the previous network.
_Avoid_: Version (that is the engine's), iteration

**Pilot network**:
A **Network** trained on a small amount of **Training data** to prove the pipeline works before a full **Generation** is run.

## Search

**Lazy SMP**:
Several workers searching the same position at once, each running its own full search, sharing only the **Transposition table**. The work is never divided up: a worker gains by finding results the others have already stored.
_Avoid_: Parallel search (covers schemes that divide the tree)

**Main worker**:
The worker that obeys the search's limits, reports its progress and supplies the best move. With one thread it is the only worker.
_Avoid_: Main thread (ambiguous with the thread that handles UCI commands), master

**Helper**:
Any worker other than the **Main worker**. It searches only to fill the **Transposition table**, until the main worker's search ends.
_Avoid_: Slave, helper thread

**Transposition table**:
A table, shared by every worker, that remembers results from positions already searched, keyed by Zobrist key. Reaching the same position by a different move order then reuses that work. Its size is set by the `Hash` option.
_Avoid_: Hash table, hash (except as the UCI option's name), TT (in prose)

**Pruning**:
Skipping a move or a whole node without searching it, because it is judged unable to change the result.
_Avoid_: Culling, cutting (ambiguous with a beta cutoff)

**Reduction**:
Searching a move, or a whole node, to a shallower depth than usual because it is unlikely to matter. A move reduced below its siblings' depth is searched again at full depth if it turns out better than expected.
_Avoid_: Culling, pruning (a reduced move is still searched)

**Noisy move**:
A capture, including en passant, or a promotion, whether or not the promotion captures. These are the moves searched until a position is quiet.
_Avoid_: Tactical move, forcing move (suggests checks), capture (leaves out non-capturing promotions)

**Quiet move**:
A move that neither captures nor promotes, including castling. Every move is either a **Noisy move** or a quiet one.
_Avoid_: Non-capture (includes non-capturing promotions), silent move

**Static exchange evaluation**:
Working out what a move wins or loses in material once the captures on its target square are played out, each side capturing with its least valuable attacker, including sliders uncovered behind earlier capturers, and free to stop when capturing on would lose. Pins are ignored. A **Noisy move** is good when it does not lose material by it and bad when it does; bad ones are searched after the **Quiet moves** and skipped by quiescence search out of check.
_Avoid_: SEE (in prose), exchange evaluation

**Killer move**:
A **Quiet move** that recently caused a beta cutoff at the same ply of the current search, tried in sibling nodes straight after the **Noisy moves**. Two are kept per ply, and they are forgotten at the start of each search.

**History**:
**Quiet history** and **Noisy history** together: scores learned from beta cutoffs, kept between searches and forgotten on `ucinewgame`. Each worker learns its own.
_Avoid_: History table (except for one of the arrays itself), key history (that is the record of earlier positions for **Repetition**)

**Quiet history**:
The **History** of each **Quiet move**, by colour, origin and destination square, that rises when the move causes a beta cutoff and falls when it was tried before another quiet move did. Quiet moves other than the **Killer moves** are searched in order of it.
_Avoid_: Butterfly history (except for its indexing)

**Noisy history**:
The **History** of each **Noisy move**, by colour, moved piece, destination square and captured piece, that rises when the move causes a beta cutoff and falls when it was tried before any other move did. A promotion that captures nothing counts as capturing a pawn. Noisy moves are ordered by the value of what they capture, and of what they promote to, plus it.
_Avoid_: Capture history (the usual name elsewhere, but it leaves out non-capturing promotions), tactical history

**Principal variation search**:
Searching the first move at a node with the full window and every later move with a null window just above alpha, which only proves the move is no better. At a node on the principal variation, a move whose null-window score lands inside the window is searched again with the full window for its exact score.
_Avoid_: PVS (in prose), NegaScout, scout search

**Aspiration window**:
A narrow window around the previous iteration's score, used to search the root from a modest depth onward. When the score falls outside it, the window is widened on that side and the root searched again until the score fits.

**Check extension**:
Searching a node one ply deeper than usual because the side to move is in check, so a checking line is not cut off before its point is seen. In practice this extends the checking move by one ply. Lines still end at the search's deepest ply.

**Null-move pruning**:
**Pruning** a node off the principal variation by letting the side to move pass: if a reduced-depth search after the pass still fails high, the node returns the cutoff without searching its moves. It is tried only when the static evaluation is at least beta, and not in check, straight after another pass, or when the side to move has only its king and pawns, where zugzwang makes passing unsound.

**Late move**:
A move at a node other than the TT move and the **Killer moves**: any **Noisy move**, good or bad, and any other **Quiet move**. Late does not mean last: good noisy moves are searched before the killers.

**Late move reduction**:
**Reduction** of a **Late move** searched after the first few moves at a node, by a number of plies that grows with the logarithms of the depth and the move's number, more slowly for a **Noisy move** than for a **Quiet move**. Moves that give check and every move from a node in check are not reduced. Moves on the principal variation, a **Quiet move** with good **Quiet history** and a **Noisy move** with good **Noisy history** are reduced less. A reduced move that beats alpha is searched again at full depth.
_Avoid_: LMR (in prose)

**Reverse futility pruning**:
**Pruning** a shallow node off the principal variation, not in check, whose static evaluation exceeds beta by a margin that grows with depth: the node returns its static evaluation without searching its moves. The static evaluation is first refined by the node's transposition table entry, whose score replaces it when the entry's bound shows the true score lies beyond it, or is exact, and is not a mate score. It is not tried when beta is a mate score.
_Avoid_: Static null-move pruning, RFP (in prose)

**Futility pruning**:
**Pruning** the remaining **Quiet moves** at a shallow node off the principal variation, not in check, whose static evaluation falls short of alpha by more than a margin that grows with depth, since no quiet move is likely to make up the difference. It starts only once a move has been searched with a score that is not a mate, so a node is never left with no move searched. **Noisy moves** are still searched.
_Avoid_: FP (in prose)

**Late move pruning**:
**Pruning** the remaining **Quiet moves** at a shallow node off the principal variation, not in check, once a number of moves that grows with depth has been searched, the best of them with a score that is not a mate. **Killer moves** are pruned too, so it covers more than the **Late moves** that are quiet. **Noisy moves** are still searched.
_Avoid_: Move count pruning, LMP (in prose)

**SEE pruning**:
**Pruning** a **Noisy move** at a shallow node off the principal variation, not in check, once a move has been searched with a score that is not a mate, when its **Static exchange evaluation** loses more material than the search allows. The loss allowed grows with depth and with good **Noisy history**. Poor history shrinks it, but never below zero, so a noisy move that does not lose material is never pruned. Unlike **Futility pruning** and **Late move pruning**, it skips only the move itself.
_Avoid_: SEE-based pruning
