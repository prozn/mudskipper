//! The engine's workers and the search each one runs.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use super::MAX_PLY;
use super::history::{History, Killers};
use super::ordering::MovePicker;
use super::params::{
    ASPIRATION_DELTA, ASPIRATION_MIN_DEPTH, FP_BASE_MARGIN, FP_DEPTH_MARGIN, FP_MAX_DEPTH,
    IIR_MIN_DEPTH, LMP_BASE_MOVES, LMP_DEPTH_MOVES, LMP_MAX_DEPTH, LMR_FULL_DEPTH_MOVES,
    LMR_MIN_DEPTH, NMP_BASE_REDUCTION, NMP_DEPTH_REDUCTION, NMP_MIN_DEPTH, RFP_MARGIN,
    RFP_MAX_DEPTH, SEE_PRUNING_DEPTH_MARGIN, SEE_PRUNING_HISTORY_DIVISOR,
};
use super::reduction::{LateMove, Reductions};
use super::score::{self, DRAW, INFINITY, Score};
use super::stop::StopFlag;
use super::time::TimeLimit;
use super::tt::{Bound, Entry, TranspositionTable};
use super::window::Window;
use crate::chess::{Board, Game, KeyHistory, Move, MoveList};
use crate::eval::AccumulatorStack;

/// Deepest iteration the search runs, leaving room in the principal variation table for
/// the ply below it.
const MAX_DEPTH: u32 = MAX_PLY as u32 - 1;

/// Nodes searched between checks of the stop flag and the clock, so that a stop takes
/// effect within about a millisecond without the cost of checking at every node.
const CHECK_INTERVAL: u64 = 1024;

/// The fractions of a ply [`NMP_BASE_REDUCTION`] and [`NMP_DEPTH_REDUCTION`] are written
/// in, fine enough that SPSA's smallest step changes the reduction at only a few depths.
const NMP_SCALE: i32 = 256;

/// The fractions of a move [`LMP_BASE_MOVES`] and [`LMP_DEPTH_MOVES`] are written in, fine
/// enough that SPSA's smallest step changes the count at only a few depths.
const LMP_SCALE: i32 = 100;

/// When a search stops. A search with no limits runs to the deepest supported depth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// The deepest iteration to complete.
    pub depth: Option<u32>,
    /// The hard node limit: the number of nodes after which to stop, even in the middle
    /// of an iteration.
    pub nodes: Option<u64>,
    /// The soft node limit: the number of nodes after which to start no new iteration.
    pub soft_nodes: Option<u64>,
    /// How long the search may run.
    pub time: Option<TimeLimit>,
    /// Stop after depth one if there is only one legal move at the root.
    pub stop_on_forced_move: bool,
}

/// Progress of a search, reported after each completed iteration and when it stops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report<'pv> {
    /// Consecutive completed iterations agreeing with the preceding root best move.
    #[cfg(test)]
    stability: u32,
    /// The depth of the last completed iteration.
    pub depth: u32,
    /// The deepest ply reached, counting quiescence search.
    pub seldepth: usize,
    /// The score of the principal variation.
    pub score: Score,
    /// The nodes searched so far.
    pub nodes: u64,
    /// The time since the search started.
    pub elapsed: Duration,
    /// How full the transposition table is, in permille.
    pub hashfull: u32,
    /// The principal variation, starting with the best move.
    pub pv: &'pv [Move],
}

pub(crate) enum SearchUpdate<'a> {
    Progress(&'a Report<'a>),
    ReducedThreads(usize),
}

/// The position and start time common to every worker in one table generation.
struct Root<'a> {
    game: &'a Game,
    start: Instant,
    moves: MoveList,
}

impl<'a> Root<'a> {
    fn new(game: &'a Game, tt: &TranspositionTable) -> Self {
        tt.new_search();
        Self {
            game,
            start: Instant::now(),
            moves: game.board().legal_moves(),
        }
    }

    fn forced(&self, limits: Limits) -> bool {
        limits.stop_on_forced_move && self.moves.len() == 1
    }
}

/// The engine's workers, sharing a transposition table and a stop flag.
#[derive(Debug)]
pub(crate) struct Workers {
    main: Worker,
    helpers: Vec<Worker>,
}

impl Workers {
    /// Creates the main worker with an empty table of `hash_mb` MiB.
    #[must_use]
    pub fn new(stop: StopFlag, hash_mb: usize) -> Self {
        Self {
            main: Worker::new(stop, TranspositionTable::new(hash_mb)),
            helpers: Vec::new(),
        }
    }

    /// Clears the table and forgets all history between games.
    pub fn reset(&mut self) {
        self.main.tt.clear();
        self.set_threads(self.helpers.len() + 1);
    }

    /// Replaces the table and forgets all history.
    pub fn resize_hash(&mut self, hash_mb: usize) {
        self.main.tt = TranspositionTable::new(hash_mb);
        self.set_threads(self.helpers.len() + 1);
    }

    /// Rebuilds every worker, keeping the table but forgetting history.
    pub fn set_threads(&mut self, threads: usize) {
        self.main = Worker::new(self.main.stop.clone(), self.main.tt.clone());
        self.helpers.clear();
        self.helpers.resize_with(threads - 1, || {
            Worker::new(self.main.stop.clone(), self.main.tt.clone())
        });
        self.main.helper_nodes = self.helpers.iter().map(|h| h.published.clone()).collect();
    }

    /// Starts one table generation for the whole search and returns the main worker's move.
    pub fn search(
        &mut self,
        game: &Game,
        limits: Limits,
        mut update: impl FnMut(SearchUpdate<'_>),
    ) -> Option<Move> {
        let root = Root::new(game, &self.main.tt);
        // Even a skipped or refused helper must not contribute its previous search.
        for count in &self.main.helper_nodes {
            count.0.store(0, Ordering::Relaxed);
        }
        if self.helpers.is_empty() || root.moves.is_empty() || root.forced(limits) {
            return self
                .main
                .run(&root, limits, |r| update(SearchUpdate::Progress(r)));
        }

        // Keep early helpers from consuming the budget while later ones start.
        // A fixed-size barrier would strand them if the OS refused a thread.
        let ready = OnceLock::new();
        let stop = self.main.stop.clone();
        let out_of_time = || {
            stop.is_raised()
                || limits
                    .time
                    .is_some_and(|time| root.start.elapsed() >= time.hard)
        };
        thread::scope(|scope| {
            for (index, helper) in self.helpers.iter_mut().enumerate() {
                if out_of_time() {
                    break;
                }
                let spawned = thread::Builder::new().spawn_scoped(scope, || {
                    if *ready.wait() {
                        helper.run(&root, Limits::default(), |_| {});
                    }
                });
                if spawned.is_err() {
                    update(SearchUpdate::ReducedThreads(index + 1));
                    break;
                }
            }
            let best = self.main.run(&root, limits, |report| {
                // The main worker must have a searched move before helpers can
                // exhaust a small node budget.
                if report.depth == 1 {
                    let _ = ready.set(!out_of_time());
                }
                update(SearchUpdate::Progress(report));
            });
            self.main.stop.raise();
            // A tiny local node limit can end the search without a first report.
            let _ = ready.set(false);
            best
        })
    }
}

/// Each worker writes only its own cache line. Readers need a count, with no
/// ordering relative to the worker's other writes.
#[derive(Debug, Default)]
#[repr(align(64))]
struct PublishedNodes(AtomicU64);

/// The state one search thread owns: its principal variation table, node counter, move
/// ordering statistics and the keys of the positions leading to the one it is searching,
/// plus the flag that stops it and the transposition table it shares with other threads.
///
/// History is kept from one search to the next, so a fresh worker is needed to forget it.
#[derive(Debug)]
pub struct Worker {
    pv: PvTable,
    tt: TranspositionTable,
    /// Quiet moves that caused a beta cutoff at each ply, cleared for each search.
    killers: Killers,
    /// History, learned from beta cutoffs and kept between searches.
    history: History,
    /// The late move reduction tables, refreshed for each search.
    reductions: Reductions,
    /// Keys of every position before the current one, from the game and the search.
    keys: KeyHistory,
    /// Keys of the positions before the current one since the search's root.
    tree: KeyHistory,
    /// What the search knows about each node of the current line, by ply. One frame more
    /// than [`MAX_PLY`], since quiescence enters a child at the last ply before stopping.
    stack: [Frame; MAX_PLY + 1],
    /// The **Accumulator** of each node of the current line, by ply, with as many entries
    /// as `stack`.
    accumulators: AccumulatorStack,
    nodes: u64,
    published: Arc<PublishedNodes>,
    /// The main worker adds these snapshots to its exact local count.
    helper_nodes: Vec<Arc<PublishedNodes>>,
    seldepth: usize,
    limits: Limits,
    /// When the search started.
    start: Instant,
    stop: StopFlag,
    /// Whether the stop flag and the time limit may end the search, which they may once
    /// an iteration has completed and there is a searched move to return.
    interruptible: bool,
    stopped: bool,
}

impl Worker {
    /// Returns a worker ready to search, which stops when `stop` is raised and shares
    /// `tt` with every other worker holding a clone of it.
    #[must_use]
    pub fn new(stop: StopFlag, tt: TranspositionTable) -> Self {
        Self {
            pv: PvTable::new(),
            tt,
            killers: Killers::new(),
            history: History::new(),
            reductions: Reductions::new(),
            keys: KeyHistory::new(),
            tree: KeyHistory::new(),
            stack: [Frame::ROOT; MAX_PLY + 1],
            accumulators: AccumulatorStack::new(MAX_PLY + 1),
            nodes: 0,
            published: Arc::default(),
            helper_nodes: Vec::new(),
            seldepth: 0,
            limits: Limits::default(),
            start: Instant::now(),
            stop,
            interruptible: false,
            stopped: false,
        }
    }

    /// Searches the current position of `game` until `limits` say to stop, and returns the
    /// best move, or `None` if there are no legal moves.
    ///
    /// The search deepens one ply at a time and calls `report` after each completed
    /// iteration, and once more if a node limit, the time limit or the stop flag cuts an
    /// iteration short. Once the soft node limit or the soft time limit is passed, no new
    /// iteration starts. A depth limit of 0 is treated as 1, so that there is always a
    /// searched move to report. For the same reason the time limit and the stop flag are
    /// ignored until the first iteration completes.
    ///
    /// Each search starts a new generation of the transposition table, so that what
    /// earlier searches stored is kept but replaced first. Killer moves are cleared for
    /// each search; history carries over. In the **Tune build**, each search takes up the
    /// reduction tables for the current **Search parameters**.
    pub fn search(
        &mut self,
        game: &Game,
        limits: Limits,
        report: impl FnMut(&Report<'_>),
    ) -> Option<Move> {
        self.run(&Root::new(game, &self.tt), limits, report)
    }

    /// Searches in the current table generation.
    fn run(
        &mut self,
        root: &Root<'_>,
        limits: Limits,
        mut report: impl FnMut(&Report<'_>),
    ) -> Option<Move> {
        self.start = root.start;
        self.nodes = 0;
        self.publish_nodes();
        let board = root.game.board();
        let mut best_move = *root.moves.first()?;
        self.keys.clone_from(root.game.history());
        self.tree = KeyHistory::new();
        self.stack[0] = Frame::ROOT;
        self.accumulators.refresh(board);
        self.killers = Killers::new();
        self.reductions.refresh();
        self.seldepth = 0;
        self.limits = limits;
        self.interruptible = false;
        self.stopped = false;

        let max_depth = if root.forced(limits) {
            1
        } else {
            limits.depth.unwrap_or(MAX_DEPTH).clamp(1, MAX_DEPTH)
        };
        let mut completed: Option<Iteration> = None;
        let mut previous_score = None;
        for depth in 1..=max_depth {
            if let Some(last) = &completed
                && (self.stop.is_raised() || self.soft_limit_is_reached(last))
            {
                break;
            }
            let score = self.search_root(board, depth, previous_score);
            if self.stopped {
                break;
            }
            previous_score = Some(score);
            let iteration = Iteration::new(
                completed.as_ref(),
                depth,
                self.seldepth,
                score,
                self.pv.line(0),
            );
            best_move = iteration.pv[0];
            report(&iteration.report(self.total_nodes(), self.start.elapsed(), self.tt.hashfull()));
            completed = Some(iteration);
            self.interruptible = true;
        }
        if self.stopped
            && let Some(iteration) = &completed
        {
            report(&iteration.report(self.total_nodes(), self.start.elapsed(), self.tt.hashfull()));
        }
        self.publish_nodes();
        Some(best_move)
    }

    /// Searches the root `board` to `depth` plies and returns its exact score, unless the
    /// search stops first.
    ///
    /// From [`ASPIRATION_MIN_DEPTH`] on, the search starts with a narrow window around
    /// `previous`, the score of the iteration before. Each time the score falls outside
    /// the window, the window is widened on that side and the root searched again, until
    /// the score lands inside it.
    fn search_root(&mut self, board: &Board, depth: u32, previous: Option<i32>) -> i32 {
        let mut delta = ASPIRATION_DELTA.get();
        let mut window = match previous {
            Some(previous) if depth >= ASPIRATION_MIN_DEPTH.get() as u32 => {
                Window::aspiration(previous, delta)
            }
            _ => Window::FULL,
        };
        loop {
            let score = self.negamax(board, depth, 0, window, Node::Pv);
            if self.stopped || window.contains(score) {
                return score;
            }
            window = if score <= window.alpha() {
                window.widened_down(score, delta)
            } else {
                window.widened_up(score, delta)
            };
            delta += delta / 2;
        }
    }

    /// Searches `board`, `ply` plies from the root, to `depth` plies and returns its score
    /// within `window`.
    ///
    /// After the first move, each move is searched with a null window just above alpha
    /// (principal variation search). Only at a node on the principal variation, and only
    /// when the score lands inside the window, is the move searched again with the full
    /// window, to find its exact score.
    ///
    /// Off the principal variation, a transposition table entry at least `depth` deep
    /// whose bound settles the window is returned without searching.
    ///
    /// A node whose side to move is in check is searched one ply deeper (check extension),
    /// so that a checking line is not cut off before its point is seen. That includes a
    /// node in check at depth 0, which searches every evasion rather than dropping into
    /// quiescence. Extensions deepen the search but never lengthen a line past the ply
    /// limit just below [`MAX_PLY`], where a node returns its static evaluation.
    ///
    /// Off the principal variation and out of check, a node whose static evaluation is well
    /// above beta may return a cutoff without searching its moves, as
    /// [`Worker::eval_cutoff`] describes.
    ///
    /// A node at least [`IIR_MIN_DEPTH`] deep with no transposition table move is searched
    /// one ply shallower: with no good move to try first, a full-depth search would mostly
    /// be wasted effort.
    ///
    /// **Late moves** after the first few are searched to a reduced depth first, as
    /// [`Worker::late_move_reduction`] describes.
    ///
    /// At shallow nodes off the principal variation and out of check, the remaining quiet
    /// moves are skipped once they look unable to raise alpha or enough moves have been
    /// searched, as [`prunes_quiet`] describes, and a noisy move is skipped when it loses
    /// too much material, as [`prunes_noisy`] describes.
    ///
    /// A quiet move causing a beta cutoff becomes a killer move at this ply, and the
    /// history are updated as [`History::update_on_cutoff`] describes.
    fn negamax(
        &mut self,
        board: &Board,
        mut depth: u32,
        ply: usize,
        mut window: Window,
        node: Node,
    ) -> i32 {
        debug_assert!(ply < MAX_PLY, "ply {ply} is out of bounds");
        self.pv.clear(ply);
        let in_check = board.in_check();
        if in_check {
            depth += 1;
        }
        if depth == 0 {
            return self.quiescence(board, ply, window);
        }
        if self.should_stop() {
            return DRAW;
        }
        self.count_node(ply);
        if ply > 0 && self.is_draw(board, ply) {
            return DRAW;
        }
        if ply >= MAX_PLY - 1 {
            return self.evaluate(board, ply);
        }

        let tt_entry = self.tt.probe(board.key(), ply);
        if let Some(score) = tt_cutoff(tt_entry, node, depth, window) {
            return score;
        }
        let static_eval = self.record_static_eval(board, ply, in_check, tt_entry);
        if let Some(score) = self.eval_cutoff(board, node, depth, ply, window, tt_entry) {
            return score;
        }
        let tt_move = tt_move(board, tt_entry);
        if tt_move.is_none() && depth >= IIR_MIN_DEPTH.get() as u32 {
            depth -= 1;
        }

        let original_window = window;
        let mut best = -INFINITY;
        let mut best_move = None;
        let mut legal_moves = 0;
        let mut quiets_tried = MoveList::new();
        let mut noisies_tried = MoveList::new();
        let mut picker = MovePicker::new(board, tt_move, self.killers.get(ply));
        while let Some(mv) = picker.next_move(&self.history) {
            if prunes_quiet(mv, node, depth, static_eval, best, window, legal_moves) {
                picker.skip_quiets();
                continue;
            }
            if prunes_noisy(board, mv, node, depth, static_eval, best, &self.history)
                || !board.is_legal(mv)
            {
                continue;
            }
            legal_moves += 1;
            let child = self.make_and_prefetch(board, mv);
            let order = if legal_moves == 1 {
                Order::First
            } else if !in_check
                && picker.is_handing_out_late_moves()
                && is_reducible(&child, depth, legal_moves)
            {
                let reduction = self.late_move_reduction(board, mv, node, depth, legal_moves);
                Order::Later { reduction }
            } else {
                Order::Later { reduction: 0 }
            };
            self.enter(board, ply, Reached::Move(mv));
            let score = self.search_child(&child, depth - 1, ply + 1, window, node, order);
            self.leave();
            if self.stopped {
                return DRAW;
            }
            if score > best {
                best = score;
                if score > window.alpha() {
                    best_move = Some(mv);
                    self.pv.update(ply, mv);
                    if score >= window.beta() {
                        self.record_cutoff(board, ply, mv, &quiets_tried, &noisies_tried, depth);
                        break;
                    }
                    window.raise_alpha(score);
                }
            }
            if mv.is_noisy() {
                noisies_tried.push(mv);
            } else {
                quiets_tried.push(mv);
            }
        }
        if legal_moves == 0 {
            return if in_check { score::mated_in(ply) } else { DRAW };
        }
        self.tt.store(
            board.key(),
            ply,
            Entry {
                mv: best_move,
                score: best,
                eval: static_eval,
                depth,
                bound: bound(best, original_window),
            },
        );
        best
    }

    /// Returns the child board after applying `mv`. Prefetches its transposition table
    /// bucket as soon as the key is known so the fetch can overlap [`Self::enter`].
    fn make_and_prefetch(&self, board: &Board, mv: Move) -> Board {
        let child = board.make(mv);
        self.tt.prefetch(child.key());
        child
    }

    /// Searches `child`, reached by the move at `order` from a node of kind `node` searched
    /// with `window`, to `depth` plies at `ply`, and returns its score from the parent's
    /// point of view.
    ///
    /// The first move is searched with the full window. Later moves get a null window just
    /// above alpha, and only at a node on the principal variation, when that score lands
    /// inside the window, a full-window re-search (principal variation search).
    ///
    /// A move with a reduction is first searched that many plies shallower with the null
    /// window, and searched again at full depth only if it beats alpha there.
    fn search_child(
        &mut self,
        child: &Board,
        depth: u32,
        ply: usize,
        window: Window,
        node: Node,
        order: Order,
    ) -> i32 {
        let reduction = match order {
            Order::First => return -self.negamax(child, depth, ply, window.negated(), node),
            Order::Later { reduction } => reduction,
        };
        debug_assert!(
            reduction < depth.max(1),
            "reduction {reduction} leaves no depth of {depth}"
        );
        let scout = window.null_above_alpha().negated();
        let mut score = -self.negamax(child, depth - reduction, ply, scout, Node::NonPv);
        if reduction > 0 && score > window.alpha() && !self.stopped {
            score = -self.negamax(child, depth, ply, scout, Node::NonPv);
        }
        if node == Node::Pv && window.contains(score) && !self.stopped {
            -self.negamax(child, depth, ply, window.negated(), Node::Pv)
        } else {
            score
        }
    }

    /// The plies by which to reduce the late move `mv` from `board` (late move reduction),
    /// the `move_number`th legal move searched from a node of kind `node` searched to
    /// `depth` plies.
    ///
    /// The amount comes from a table that grows with the logarithms of the depth and move
    /// number, a milder one for noisy moves than for quiet ones, adjusted by the move's
    /// history, as [`Reductions::reduction`] describes. The reduction is a ply smaller on
    /// the principal variation and always leaves at least one ply to search. The caller
    /// reduces only late moves that [`is_reducible`] allows, from a node not in check.
    fn late_move_reduction(
        &self,
        board: &Board,
        mv: Move,
        node: Node,
        depth: u32,
        move_number: u32,
    ) -> u32 {
        let late_move = if mv.is_noisy() {
            LateMove::Noisy {
                history: self.history.noisy().get(board, mv),
            }
        } else {
            LateMove::Quiet {
                history: self.history.quiet().get(board.side_to_move(), mv),
            }
        };
        let pv_bonus = u32::from(node == Node::Pv);
        self.reductions
            .reduction(late_move, depth, move_number)
            .saturating_sub(pv_bonus)
            .min(depth - 2)
    }

    /// Returns the score to cut off with at `board`, `ply` plies from the root and `depth`
    /// plies deep and searched with `window`, without searching its moves, if its static
    /// evaluation stands far enough above beta: either the static evaluation itself, as
    /// [`reverse_futility_prunes`] describes, or the score of a null-move search, as
    /// [`Worker::null_move_cutoff`] describes. Reverse futility pruning tests the static
    /// evaluation refined by the node's transposition table `tt_entry`, as
    /// [`refined_eval`] describes, and returns that. A node in check has no static
    /// evaluation and is never cut off.
    fn eval_cutoff(
        &mut self,
        board: &Board,
        node: Node,
        depth: u32,
        ply: usize,
        window: Window,
        tt_entry: Option<Entry>,
    ) -> Option<i32> {
        let eval = self.stack[ply].static_eval?;
        let earlier = ply.checked_sub(2).and_then(|up| self.stack[up].static_eval);
        let improving = is_improving(eval, earlier);
        let refined = refined_eval(eval, tt_entry);
        if reverse_futility_prunes(node, depth, refined, improving, window.beta()) {
            return Some(refined);
        }
        self.null_move_cutoff(board, node, depth, ply, window)
    }

    /// Gives the opponent a free move from `board`, `ply` plies from the root, `depth`
    /// plies deep and searched with `window`, and returns the score to cut off with if a
    /// reduced search still fails high (null-move pruning).
    ///
    /// The null move is tried only off the principal variation, out of check, when the
    /// static evaluation is at least beta, beta is not a mate score, and from
    /// [`NMP_MIN_DEPTH`] on. It is not tried
    /// straight after another null move, or when the side to move has only its king and
    /// pawns, where being obliged to move can be a disadvantage (zugzwang) that passing
    /// would hide. An unproven mate score is returned as beta.
    fn null_move_cutoff(
        &mut self,
        board: &Board,
        node: Node,
        depth: u32,
        ply: usize,
        window: Window,
    ) -> Option<i32> {
        let beta = window.beta();
        let frame = self.stack[ply];
        if node == Node::Pv
            || frame.static_eval.is_none_or(|eval| eval < beta)
            || score::is_mate(beta)
            || depth < NMP_MIN_DEPTH.get() as u32
            || frame.null_ply == Some(ply)
            || !board.has_non_pawn_material(board.side_to_move())
        {
            return None;
        }
        let reduction = null_move_reduction(depth);
        let child = board.pass();
        self.enter(board, ply, Reached::NullMove);
        let score = -self.negamax(
            &child,
            depth.saturating_sub(reduction + 1),
            ply + 1,
            window.null_below_beta().negated(),
            Node::NonPv,
        );
        self.leave();
        if self.stopped || score < beta {
            return None;
        }
        Some(if score::is_mate(score) { beta } else { score })
    }

    /// Searches only noisy moves from `board`, `ply` plies from the root, until the
    /// position is quiet, and returns its score within `window`.
    ///
    /// The side to move may stand pat on the static evaluation instead of capturing, and
    /// noisy moves that lose material by static exchange evaluation are skipped, the TT
    /// move included. In check it may not stand pat, and every evasion is searched so that
    /// mates are seen.
    ///
    /// Stalemate is not detected when the side to move is not in check: it stands pat on
    /// the static evaluation even with no legal move. Detecting it would need a full
    /// legal-move generation at every quiet node, which costs more than it gains, so this
    /// is deliberate. The main search scores stalemate as a draw, so from depth 2 upwards
    /// a stalemating move is seen as one; at depth 1 the engine may play into stalemate.
    ///
    /// Every node probes the transposition table and returns an entry whose bound settles
    /// the window, and stores its result at depth 0, so that main search entries win
    /// replacement.
    fn quiescence(&mut self, board: &Board, ply: usize, mut window: Window) -> i32 {
        if self.should_stop() {
            return DRAW;
        }
        self.count_node(ply);
        if self.is_draw(board, ply) {
            return DRAW;
        }
        if ply >= MAX_PLY {
            return self.evaluate(board, ply);
        }

        let tt_entry = self.tt.probe(board.key(), ply);
        if let Some(entry) = tt_entry
            && entry.cuts_off(window)
        {
            return entry.score;
        }

        let original_window = window;
        let in_check = board.in_check();
        let mut best = -INFINITY;
        let mut eval = None;
        let tt_move = tt_move(board, tt_entry);
        let mut moves = if in_check {
            MovePicker::new(board, tt_move, [None; 2])
        } else {
            let static_eval = self.static_eval(board, ply, tt_entry);
            eval = Some(static_eval);
            best = static_eval;
            if best >= window.beta() {
                self.tt.store(
                    board.key(),
                    ply,
                    Entry {
                        mv: None,
                        score: best,
                        eval,
                        depth: 0,
                        bound: bound(best, original_window),
                    },
                );
                return best;
            }
            window.raise_alpha(best);
            MovePicker::good_noisy(board, tt_move)
        };

        let mut best_move = None;
        let mut legal_moves = 0;
        while let Some(mv) = moves.next_move(&self.history) {
            if !board.is_legal(mv) {
                continue;
            }
            legal_moves += 1;
            let child = self.make_and_prefetch(board, mv);
            self.enter(board, ply, Reached::Move(mv));
            let score = -self.quiescence(&child, ply + 1, window.negated());
            self.leave();
            if self.stopped {
                return DRAW;
            }
            if score > best {
                best = score;
                if score > window.alpha() {
                    best_move = Some(mv);
                    if score >= window.beta() {
                        break;
                    }
                    window.raise_alpha(score);
                }
            }
        }
        if in_check && legal_moves == 0 {
            return score::mated_in(ply);
        }
        self.tt.store(
            board.key(),
            ply,
            Entry {
                mv: best_move,
                score: best,
                eval,
                depth: 0,
                bound: bound(best, original_window),
            },
        );
        best
    }

    /// Records that `mv` caused a beta cutoff in `board`, `ply` plies from the root, after
    /// the quiet moves `quiets` and the noisy moves `noisies` failed to, `depth` plies
    /// deep. A quiet move that cuts off also becomes a killer move at `ply`.
    fn record_cutoff(
        &mut self,
        board: &Board,
        ply: usize,
        mv: Move,
        quiets: &[Move],
        noisies: &[Move],
        depth: u32,
    ) {
        if !mv.is_noisy() {
            self.killers.update(ply, mv);
        }
        self.history
            .update_on_cutoff(board, mv, quiets, noisies, depth);
    }

    /// Records the static evaluation of `board`, `ply` plies from the root, on the stack and
    /// returns it, reading it from its transposition table `entry` when that holds one. A
    /// node `in_check` is not evaluated and records `None`.
    fn record_static_eval(
        &mut self,
        board: &Board,
        ply: usize,
        in_check: bool,
        entry: Option<Entry>,
    ) -> Option<i32> {
        let eval = (!in_check).then(|| self.static_eval(board, ply, entry));
        self.stack[ply].static_eval = eval;
        eval
    }

    fn publish_nodes(&self) {
        self.published.0.store(self.nodes, Ordering::Relaxed);
    }

    fn total_nodes(&self) -> u64 {
        self.helper_nodes.iter().fold(self.nodes, |total, count| {
            total + count.0.load(Ordering::Relaxed)
        })
    }

    /// Reports whether the limits or the stop flag say the search must stop, and if so
    /// marks it stopped.
    fn should_stop(&mut self) -> bool {
        if self.limits.nodes.is_some_and(|limit| self.nodes >= limit)
            || (self.nodes.is_multiple_of(CHECK_INTERVAL) && self.check_limits())
        {
            self.stopped = true;
        }
        self.stopped
    }

    /// Exchange counts and check the clock only at intervals. The local node limit
    /// is still checked at every node, so a single worker stops exactly on the limit.
    #[cold]
    fn check_limits(&self) -> bool {
        self.publish_nodes();
        self.limits
            .nodes
            .is_some_and(|limit| self.total_nodes() >= limit)
            || (self.interruptible && (self.stop.is_raised() || self.hard_time_is_up()))
    }

    /// Reports whether the soft node limit or the soft time limit says to start no new
    /// iteration.
    fn soft_limit_is_reached(&self, last: &Iteration) -> bool {
        self.limits
            .soft_nodes
            .is_some_and(|limit| self.total_nodes() >= limit)
            || self.limits.time.is_some_and(|time| {
                self.start.elapsed() >= time.soft_after((last.depth > 1).then_some(last.stability))
            })
    }

    /// Reports whether the time limit says to stop at once.
    fn hard_time_is_up(&self) -> bool {
        self.limits
            .time
            .is_some_and(|time| self.start.elapsed() >= time.hard)
    }

    /// Counts a node searched at `ply`.
    fn count_node(&mut self, ply: usize) {
        self.nodes += 1;
        self.seldepth = self.seldepth.max(ply);
    }

    /// Records that the search is moving on from `board`, `ply` plies from the root, to
    /// the child it `reached` by a move or a null move.
    fn enter(&mut self, board: &Board, ply: usize, reached: Reached) {
        self.keys.push(board.key());
        self.tree.push(board.key());
        self.stack[ply + 1].null_ply = match reached {
            Reached::Move(mv) => {
                self.accumulators.make(ply, board, mv);
                self.stack[ply].null_ply
            }
            Reached::NullMove => {
                self.accumulators.pass(ply);
                Some(ply + 1)
            }
        };
    }

    /// The static evaluation of `board`, `ply` plies from the root, read from its
    /// transposition table `entry` when that holds one.
    fn static_eval(&self, board: &Board, ply: usize, entry: Option<Entry>) -> i32 {
        entry
            .and_then(|entry| entry.eval)
            .unwrap_or_else(|| self.evaluate(board, ply))
    }

    /// Evaluates `board`, `ply` plies from the root, with the network, from the
    /// accumulator `enter` left for it. The score stays below any mate score.
    fn evaluate(&self, board: &Board, ply: usize) -> i32 {
        score::clamp_eval(self.accumulators.get(ply).evaluate(board.side_to_move()))
    }

    /// Undoes the matching [`Worker::enter`] on returning from a child.
    fn leave(&mut self) {
        self.keys.pop();
        self.tree.pop();
    }

    /// Reports whether `board`, `ply` plies from the root, is drawn by repetition, the
    /// fifty-move rule or insufficient material.
    ///
    /// A position that already occurred since the root counts as a repetition: if
    /// repeating is best now, it stays best when the position comes round again. Earlier
    /// positions in the game count only once they make a threefold repetition. Positions
    /// from before the line's last null move are never compared: the null move is not a
    /// real move, so a position before it cannot recur after it.
    fn is_draw(&self, board: &Board, ply: usize) -> bool {
        // With no null move on the line, only the halfmove clock limits the comparison.
        let lookback = self.stack[ply]
            .null_ply
            .map_or(usize::MAX, |null| ply - null);
        self.tree.repetitions_within(board, lookback) > 0
            || self.keys.repetitions_within(board, lookback) >= 2
            || board.is_fifty_move_draw()
            || board.has_insufficient_material()
    }
}

/// Reports whether a node of kind `node`, `depth` plies deep with evaluation `eval`, stands
/// so far above `beta` that it may return `eval` without searching (reverse futility
/// pruning). The caller passes the static evaluation refined as [`refined_eval`] describes.
///
/// The margin is [`RFP_MARGIN`] per ply of depth, less one ply when the node is
/// `improving`, as [`is_improving`] describes: a rising evaluation is likelier to hold up
/// under search, so it needs less to spare.
///
/// Only nodes off the principal variation, out of check (which the caller rules out by
/// having a static evaluation) and at most [`RFP_MAX_DEPTH`] deep are pruned, and never
/// when `beta` is a mate score, which a static evaluation cannot prove.
fn reverse_futility_prunes(node: Node, depth: u32, eval: i32, improving: bool, beta: i32) -> bool {
    let margin_plies = depth.saturating_sub(u32::from(improving));
    node == Node::NonPv
        && depth <= RFP_MAX_DEPTH.get() as u32
        && !score::is_mate(beta)
        && eval - RFP_MARGIN.get() * margin_plies as i32 >= beta
}

/// The evaluation reverse futility pruning tests for a node whose static evaluation is
/// `eval`, refined by the searched score in its transposition table `entry`: the score
/// replaces `eval` when its bound says the true score lies beyond `eval` on the score's
/// side, or when it is exact. A mate score never does: a static estimate must not carry
/// an unproven mate into the pruning test or the score it returns.
fn refined_eval(eval: i32, entry: Option<Entry>) -> i32 {
    let Some(Entry { score, bound, .. }) = entry.filter(|entry| !score::is_mate(entry.score))
    else {
        return eval;
    };
    let refines = match bound {
        Bound::Lower => score > eval,
        Bound::Upper => score < eval,
        Bound::Exact => true,
    };
    if refines { score } else { eval }
}

/// Reports whether a node whose static evaluation is `eval` is improving: its evaluation
/// has risen since `earlier`, that of the node two plies up, where the same side was to
/// move. A node in check has no static evaluation, so a node whose ancestor two plies up
/// was in check, or that has none, as at the root and the ply below it, is not improving.
fn is_improving(eval: i32, earlier: Option<i32>) -> bool {
    earlier.is_some_and(|earlier| eval > earlier)
}

/// Reports whether a late move that reached `child` as the `move_number`th legal move
/// searched, from a node `depth` plies deep not in check, may be reduced (late move
/// reduction): only from [`LMR_MIN_DEPTH`] on, after the first [`LMR_FULL_DEPTH_MOVES`],
/// and when it does not give check. The attack test for check comes last, as the costliest.
fn is_reducible(child: &Board, depth: u32, move_number: u32) -> bool {
    depth >= LMR_MIN_DEPTH.get() as u32
        && move_number > LMR_FULL_DEPTH_MOVES.get() as u32
        && !child.in_check()
}

/// Returns the static evaluation `static_eval` of a node of kind `node` if moves may be
/// pruned there at all, given the best score `best` so far.
///
/// Moves are pruned only off the principal variation and out of check (where `static_eval`
/// is `None`), and only once a move has been searched with a score that is not a mate, so
/// that a node never skips every move and is mistaken for checkmate or stalemate, and a
/// mate found below it is never hidden. Before any move is searched, `best` is
/// `-INFINITY`, which counts as a mate score.
fn pruning_eval(node: Node, static_eval: Option<i32>, best: i32) -> Option<i32> {
    static_eval.filter(|_| node == Node::NonPv && !score::is_mate(best))
}

/// Reports whether `mv` is a quiet move that, with the quiet moves after it, may be
/// skipped at a node of kind `node`, `depth` plies deep with static evaluation
/// `static_eval`, given the best score `best` so far, the node's `window` and the
/// `legal_moves` already searched.
///
/// Quiet moves are skipped only where [`pruning_eval`] allows pruning. There, they are
/// skipped when the static evaluation plus a margin growing with depth cannot reach alpha
/// (futility pruning), or once enough moves for the depth have been searched (late move
/// pruning).
fn prunes_quiet(
    mv: Move,
    node: Node,
    depth: u32,
    static_eval: Option<i32>,
    best: i32,
    window: Window,
    legal_moves: u32,
) -> bool {
    if mv.is_noisy() {
        return false;
    }
    let Some(eval) = pruning_eval(node, static_eval, best) else {
        return false;
    };
    let futile = depth <= FP_MAX_DEPTH.get() as u32
        && eval + FP_BASE_MARGIN.get() + FP_DEPTH_MARGIN.get() * depth as i32 <= window.alpha();
    let late = depth <= LMP_MAX_DEPTH.get() as u32 && legal_moves >= late_move_pruning_count(depth);
    futile || late
}

/// The plies a null move's search is reduced by at `depth`, beyond the ply the null move
/// itself takes: [`NMP_BASE_REDUCTION`] plus [`NMP_DEPTH_REDUCTION`] per ply, in
/// [`NMP_SCALE`]ths of a ply, rounded down.
fn null_move_reduction(depth: u32) -> u32 {
    let reduction =
        (NMP_BASE_REDUCTION.get() + NMP_DEPTH_REDUCTION.get() * depth as i32) / NMP_SCALE;
    u32::try_from(reduction).unwrap_or(0)
}

/// The number of moves searched at `depth` before late move pruning skips quiet moves:
/// [`LMP_BASE_MOVES`] plus [`LMP_DEPTH_MOVES`] per ply of depth, squared, in
/// [`LMP_SCALE`]ths of a move, rounded down.
fn late_move_pruning_count(depth: u32) -> u32 {
    let depth = depth as i32;
    let count = (LMP_BASE_MOVES.get() + LMP_DEPTH_MOVES.get() * depth * depth) / LMP_SCALE;
    u32::try_from(count).unwrap_or(0)
}

/// Reports whether `mv`, a noisy move on `board`, may be skipped at a node of kind `node`,
/// `depth` plies deep with static evaluation `static_eval`, given the best score `best` so
/// far (SEE pruning).
///
/// Noisy moves are skipped only where [`pruning_eval`] allows pruning, at most
/// [`FP_MAX_DEPTH`] deep, when static exchange evaluation falls below the
/// [`see_pruning_threshold`] for the depth and the move's noisy history in `history`.
fn prunes_noisy(
    board: &Board,
    mv: Move,
    node: Node,
    depth: u32,
    static_eval: Option<i32>,
    best: i32,
    history: &History,
) -> bool {
    mv.is_noisy()
        && depth <= FP_MAX_DEPTH.get() as u32
        && pruning_eval(node, static_eval, best).is_some()
        && !board.see_ge(
            mv,
            see_pruning_threshold(depth, history.noisy().get(board, mv)),
        )
}

/// The material, in centipawns, below which static exchange evaluation lets SEE pruning
/// skip a noisy move `depth` plies deep with noisy history `noisy_history`.
///
/// The threshold falls with depth and with good history, and never rises above zero, so a
/// noisy move that does not lose material is never skipped however bad its history.
fn see_pruning_threshold(depth: u32, noisy_history: i32) -> i32 {
    (-SEE_PRUNING_DEPTH_MARGIN.get() * depth as i32
        - noisy_history / SEE_PRUNING_HISTORY_DIVISOR.get())
    .min(0)
}

/// Whether a node lies on the principal variation: the root, the first move searched from
/// each node that does, and any later move re-searched there with the full window. Only
/// nodes off it take transposition table cutoffs, so that the principal variation is
/// searched rather than read back from the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    Pv,
    NonPv,
}

/// The score of the transposition table `entry` if it settles `window` for a node of kind
/// `node` searched to `depth` plies: only off the principal variation, and only from an
/// entry searched at least as deep.
fn tt_cutoff(entry: Option<Entry>, node: Node, depth: u32, window: Window) -> Option<i32> {
    entry
        .filter(|entry| node == Node::NonPv && entry.depth >= depth && entry.cuts_off(window))
        .map(|entry| entry.score)
}

/// What the search knows about one node of the current line.
#[derive(Clone, Copy, Debug)]
struct Frame {
    /// The node's static evaluation, set by the main search: `None` in check, where the
    /// search does not evaluate.
    static_eval: Option<i32>,
    /// The ply of the node reached by the line's last null move, if there is one.
    null_ply: Option<usize>,
}

impl Frame {
    /// The frame of the search's root, which no null move precedes.
    const ROOT: Self = Self {
        static_eval: None,
        null_ply: None,
    };
}

/// Where a move falls in its node's move order, as the child search needs to know it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    /// The first legal move, searched with the full window and never reduced.
    First,
    /// A later legal move, searched with a null window after a `reduction` of that many
    /// plies (late move reduction), which may be none.
    Later { reduction: u32 },
}

/// How the search reached a node from its parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reached {
    Move(Move),
    NullMove,
}

/// The move from `entry` to search first in `board`, if it has one that is pseudo-legal
/// there. A move stored under the same key may still belong to another position.
fn tt_move(board: &Board, entry: Option<Entry>) -> Option<Move> {
    entry
        .and_then(|entry| entry.mv)
        .filter(|&mv| board.is_pseudo_legal(mv))
}

/// The bound of a fail-soft search of `window` that returned `best`.
fn bound(best: i32, window: Window) -> Bound {
    if best >= window.beta() {
        Bound::Lower
    } else if best > window.alpha() {
        Bound::Exact
    } else {
        Bound::Upper
    }
}

/// The result of a completed iteration of iterative deepening.
#[derive(Debug)]
struct Iteration {
    stability: u32,
    depth: u32,
    seldepth: usize,
    score: Score,
    pv: Vec<Move>,
}

impl Iteration {
    /// Only an exact, completed root search contributes to best-move stability.
    fn new(previous: Option<&Self>, depth: u32, seldepth: usize, score: i32, pv: &[Move]) -> Self {
        let stability = match previous {
            Some(last) if last.pv[0] == pv[0] => last.stability + 1,
            _ => 0,
        };
        Self {
            depth,
            seldepth,
            score: Score::from_internal(score),
            pv: pv.to_vec(),
            stability,
        }
    }

    /// Reports this iteration with the search's current node count, elapsed time and
    /// transposition table fill.
    fn report(&self, nodes: u64, elapsed: Duration, hashfull: u32) -> Report<'_> {
        Report {
            #[cfg(test)]
            stability: self.stability,
            depth: self.depth,
            seldepth: self.seldepth,
            score: self.score,
            nodes,
            elapsed,
            hashfull,
            pv: &self.pv,
        }
    }
}

/// The principal variation found below each ply of the current search line, stored as a
/// triangular table.
#[derive(Debug)]
struct PvTable {
    moves: Box<[[Move; MAX_PLY]]>,
    lengths: [usize; MAX_PLY],
}

impl PvTable {
    /// Returns a table with every line empty.
    fn new() -> Self {
        Self {
            moves: vec![[Move::NULL; MAX_PLY]; MAX_PLY].into_boxed_slice(),
            lengths: [0; MAX_PLY],
        }
    }

    /// Empties the line at `ply`.
    fn clear(&mut self, ply: usize) {
        self.lengths[ply] = 0;
    }

    /// Makes `mv` followed by the line at `ply + 1` the line at `ply`.
    fn update(&mut self, ply: usize, mv: Move) {
        let child_len = self.lengths[ply + 1];
        let (parent, child) = self.moves.split_at_mut(ply + 1);
        let line = &mut parent[ply];
        line[0] = mv;
        line[1..=child_len].copy_from_slice(&child[0][..child_len]);
        self.lengths[ply] = child_len + 1;
    }

    /// The principal variation at `ply`.
    fn line(&self, ply: usize) -> &[Move] {
        &self.moves[ply][..self.lengths[ply]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stability_only_advances_on_completed_depths() {
        // The first winning mate score fails high, even if the search finds a shorter mate later.
        let game = Game::new(Board::from_fen("8/8/6k1/8/8/8/R7/1R4K1 w - - 0 1").unwrap());
        let mut worker = Worker::new(StopFlag::new(), TranspositionTable::new(1));
        let mut reports = Vec::new();
        worker.search(
            &game,
            Limits {
                depth: Some(16),
                ..Limits::default()
            },
            |r| {
                reports.push((r.depth, r.pv[0], r.stability, r.score));
            },
        );
        assert_eq!(reports.len(), 16);
        assert_eq!(reports[0].2, 0);
        assert!(
            reports.array_windows().any(|[previous, current]| {
                current.0 >= ASPIRATION_MIN_DEPTH.get() as u32
                    && matches!(previous.3, Score::Centipawns(_))
                    && matches!(current.3, Score::Mate(moves) if moves > 0)
            }),
            "expected a fail-high from centipawns to mate: {reports:?}"
        );
        for [(_, last, count, _), (_, best, next, _)] in reports.array_windows() {
            assert_eq!(*next, if best == last { count + 1 } else { 0 });
        }

        // Interrupt the second depth of a fresh search on the same worker.
        let mut stopped = Vec::new();
        worker.search(
            &game,
            Limits {
                nodes: Some(100),
                ..Limits::default()
            },
            |r| {
                stopped.push((r.depth, r.stability));
            },
        );
        assert_eq!(stopped, [(1, 0), (1, 0)]);
    }

    #[test]
    fn stability_counts_consecutive_agreements_in_this_search() {
        let moves = Board::startpos().legal_moves();
        let (a, b) = (moves[0], moves[1]);
        let mut previous = None;
        for (depth, (best, expected)) in (1..).zip([(a, 0), (a, 1), (a, 2), (b, 0), (b, 1)]) {
            let iteration = Iteration::new(previous.as_ref(), depth, 1, DRAW, &[best]);
            assert_eq!(iteration.stability, expected);
            previous = Some(iteration);
        }
    }

    #[test]
    fn soft_node_limit_finishes_the_crossing_iteration_and_starts_no_other() {
        const SOFT_NODES: u64 = 2_000;
        const MAX_DEPTH: u32 = 12;
        let limits = Limits {
            depth: Some(MAX_DEPTH),
            soft_nodes: Some(SOFT_NODES),
            ..Limits::default()
        };
        let mut worker = Worker::new(StopFlag::new(), TranspositionTable::new(1));
        let mut reports = Vec::new();
        worker.search(&Game::new(Board::startpos()), limits, |report| {
            reports.push((report.depth, report.nodes));
        });

        let depths: Vec<u32> = reports.iter().map(|&(depth, _)| depth).collect();
        let want: Vec<u32> = (1..=depths.len() as u32).collect();
        assert_eq!(depths, want, "one report per completed iteration");
        assert!(depths.len() < MAX_DEPTH as usize, "reports {reports:?}");
        let [.., (_, before), (_, last)] = reports[..] else {
            panic!("the limit should be crossed after the first iteration: {reports:?}");
        };
        assert!(before < SOFT_NODES, "reports {reports:?}");
        assert!(last >= SOFT_NODES, "reports {reports:?}");
    }

    /// A transposition table entry holding `score` with `bound`.
    fn entry_with(score: i32, bound: Bound) -> Entry {
        Entry {
            mv: None,
            score,
            eval: Some(0),
            depth: 5,
            bound,
        }
    }

    #[test]
    fn a_lower_bound_above_the_eval_refines_it() {
        assert_eq!(refined_eval(10, Some(entry_with(50, Bound::Lower))), 50);
    }

    #[test]
    fn a_lower_bound_below_the_eval_leaves_it() {
        assert_eq!(refined_eval(10, Some(entry_with(-30, Bound::Lower))), 10);
    }

    #[test]
    fn an_upper_bound_below_the_eval_refines_it() {
        assert_eq!(refined_eval(10, Some(entry_with(-30, Bound::Upper))), -30);
    }

    #[test]
    fn an_upper_bound_above_the_eval_leaves_it() {
        assert_eq!(refined_eval(10, Some(entry_with(50, Bound::Upper))), 10);
    }

    #[test]
    fn an_exact_score_refines_the_eval() {
        assert_eq!(refined_eval(10, Some(entry_with(50, Bound::Exact))), 50);
        assert_eq!(refined_eval(10, Some(entry_with(-30, Bound::Exact))), -30);
    }

    #[test]
    fn a_mate_score_never_refines_the_eval() {
        let mated = score::mated_in(6);
        assert_eq!(refined_eval(10, Some(entry_with(-mated, Bound::Lower))), 10);
        assert_eq!(refined_eval(10, Some(entry_with(mated, Bound::Upper))), 10);
        assert_eq!(refined_eval(10, Some(entry_with(-mated, Bound::Exact))), 10);
        assert_eq!(refined_eval(10, Some(entry_with(mated, Bound::Exact))), 10);
    }

    #[test]
    fn with_no_entry_the_eval_stands() {
        assert_eq!(refined_eval(10, None), 10);
    }

    #[test]
    fn a_node_improves_only_on_a_higher_eval_than_two_plies_up() {
        assert!(is_improving(30, Some(10)));
        assert!(!is_improving(10, Some(10)));
        assert!(!is_improving(-20, Some(10)));
    }

    #[test]
    fn a_node_with_no_eval_two_plies_up_is_not_improving() {
        assert!(!is_improving(10, None));
    }

    #[test]
    fn reverse_futility_margin_is_a_ply_smaller_when_improving() {
        // RFP_MARGIN is 37: 111 at depth 3, or 74 when improving.
        assert!(reverse_futility_prunes(Node::NonPv, 3, 111, false, 0));
        assert!(!reverse_futility_prunes(Node::NonPv, 3, 110, false, 0));
        assert!(reverse_futility_prunes(Node::NonPv, 3, 74, true, 0));
        assert!(!reverse_futility_prunes(Node::NonPv, 3, 73, true, 0));
    }

    #[test]
    fn an_improving_node_one_ply_deep_prunes_at_beta() {
        assert!(reverse_futility_prunes(Node::NonPv, 1, 0, true, 0));
        assert!(!reverse_futility_prunes(Node::Pv, 1, 0, true, 0));
    }

    #[test]
    fn see_pruning_threshold_falls_with_depth_and_good_noisy_history() {
        assert_eq!(see_pruning_threshold(1, 0), -70);
        assert_eq!(see_pruning_threshold(4, 0), -280);
        assert_eq!(see_pruning_threshold(2, 6400), -212);
        assert_eq!(see_pruning_threshold(3, -16384), -24);
    }

    #[test]
    fn see_pruning_threshold_never_rises_above_zero() {
        assert_eq!(see_pruning_threshold(1, -16384), 0);
        assert_eq!(see_pruning_threshold(2, -16384), 0);
    }
}
