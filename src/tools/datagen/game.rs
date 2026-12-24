//! One self-play game: a random opening, then searched moves until the game ends or is
//! adjudicated.

use std::ops::RangeInclusive;

use super::record::{GameRecord, Outcome};
use super::rng::Rng;
use crate::chess::{Board, Game, Move};
use crate::search::{Limits, Score, StopFlag, TranspositionTable, Worker};

/// The score recorded for a position in which one side mates by force.
const MATE_SCORE: i16 = i16::MAX;

/// Opening, search and adjudication settings for self-play.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Settings {
    /// Minimum and maximum number of random opening plies, inclusive.
    pub opening_plies: RangeInclusive<u16>,
    /// Reject opening scores outside this many centipawns of zero.
    pub opening_score: i32,
    /// Minimum advantage in centipawns for a win.
    pub win_score: i32,
    /// Consecutive plies one side must maintain its advantage.
    pub win_plies: u32,
    /// Maximum absolute score in centipawns for a draw.
    pub draw_score: i32,
    /// Consecutive plies within the draw threshold.
    pub draw_plies: u32,
    /// The soft node limit of each move's search: no new iteration starts after it.
    pub soft_nodes: u64,
    /// The hard node limit of each move's search.
    pub hard_nodes: u64,
    /// The node limit of the search that checks an opening is balanced.
    pub opening_nodes: u64,
}

impl Default for Settings {
    /// Play 8–9 random plies and reject openings beyond ±1,000 cp at 50,000 nodes.
    /// Search each move with a soft limit of 10,000 nodes and a hard limit of 80,000.
    /// Award a win after 4 plies at least 2,500 cp ahead or a draw after 12 plies
    /// within ±4 cp.
    fn default() -> Self {
        Self {
            opening_plies: 8..=9,
            opening_score: 1_000,
            win_score: 2_500,
            win_plies: 4,
            draw_score: 4,
            draw_plies: 12,
            soft_nodes: 10_000,
            hard_nodes: 80_000,
            opening_nodes: 50_000,
        }
    }
}

impl Settings {
    pub(super) fn validate(&self) -> Result<(), &'static str> {
        if self.opening_plies.is_empty() || self.opening_score < 0 {
            return Err("invalid opening range or score");
        }
        if self.opening_nodes == 0 || self.soft_nodes == 0 || self.soft_nodes > self.hard_nodes {
            return Err("node limits must be positive with soft <= hard");
        }
        if self.win_score <= 0 || self.draw_score < 0 || self.win_plies == 0 || self.draw_plies == 0
        {
            return Err("invalid adjudication score or ply count");
        }
        Ok(())
    }
}

/// Plays one self-play game and returns it with its result, or `None` if its random
/// opening ends the game or is too lopsided.
///
/// The opening is the standard position plus a few random legal moves, picked by `rng`.
/// Every search uses `tt`, cleared first, and a fresh [`Worker`], so nothing carries over
/// from the previous game.
pub fn play_game(
    rng: &mut Rng,
    settings: &Settings,
    tt: &TranspositionTable,
) -> Option<(GameRecord, Outcome)> {
    let mut game = random_opening(rng, settings)?;
    tt.clear();
    let mut worker = Worker::new(StopFlag::new(), tt.clone());
    let opening = Limits {
        nodes: Some(settings.opening_nodes),
        ..Limits::default()
    };
    let (_, score) = search(&mut worker, &game, opening);
    match score {
        Score::Centipawns(cp) if cp.abs() <= settings.opening_score => {}
        _ => return None,
    }

    let limits = Limits {
        nodes: Some(settings.hard_nodes),
        soft_nodes: Some(settings.soft_nodes),
        ..Limits::default()
    };
    let mut record = GameRecord::new(game.board().clone());
    let mut adjudicator = Adjudicator::default();
    loop {
        if let Some(outcome) = rules_outcome(&game) {
            return Some((record, outcome));
        }
        let (mv, score) = search(&mut worker, &game, limits);
        let sign = game.board().side_to_move().sign();
        let white_score = match score {
            Score::Centipawns(cp) => Score::Centipawns(sign * cp),
            Score::Mate(moves) => Score::Mate(sign * moves),
        };
        record.push(mv, to_record(white_score));
        if let Some(outcome) = adjudicator.update(white_score, settings) {
            return Some((record, outcome));
        }
        game.play(mv);
    }
}

/// Picks a length uniformly and plays random legal moves from the standard position.
fn random_opening(rng: &mut Rng, settings: &Settings) -> Option<Game> {
    let mut game = Game::startpos();
    let range = &settings.opening_plies;
    if range.is_empty() {
        return None;
    }
    let plies = usize::from(*range.start()) + rng.below(range.len());
    for _ in 0..plies {
        let moves = game.board().legal_moves();
        if moves.is_empty() {
            return None;
        }
        game.play(moves[rng.below(moves.len())]);
    }
    rules_outcome(&game).is_none().then_some(game)
}

/// Searches the current position of `game` and returns the best move with its score,
/// from the side to move's point of view.
///
/// # Panics
///
/// Panics if the position has no legal moves, which callers rule out first.
fn search(worker: &mut Worker, game: &Game, limits: Limits) -> (Move, Score) {
    let mut score = Score::Centipawns(0);
    let mv = worker
        .search(game, limits, |report| score = report.score)
        .unwrap_or_else(|| panic!("{} has no legal moves", game.board().to_fen()));
    (mv, score)
}

/// The result the rules give the current position of `game`, if it is over: checkmate,
/// stalemate, the fifty-move rule, threefold **Repetition** or insufficient material.
fn rules_outcome(game: &Game) -> Option<Outcome> {
    let board: &Board = game.board();
    if board.legal_moves().is_empty() {
        return Some(if board.in_check() {
            Outcome::win_for(!board.side_to_move())
        } else {
            Outcome::Draw
        });
    }
    let drawn = board.is_fifty_move_draw()
        || board.has_insufficient_material()
        || game.history().repetitions(board) >= 2;
    drawn.then_some(Outcome::Draw)
}

/// Converts a white-relative score to the `i16` viriformat records, with a forced mate as
/// [`MATE_SCORE`].
fn to_record(white_score: Score) -> i16 {
    match white_score {
        Score::Centipawns(cp) => {
            cp.clamp(-i32::from(MATE_SCORE) + 1, i32::from(MATE_SCORE) - 1) as i16
        }
        Score::Mate(moves) if moves > 0 => MATE_SCORE,
        Score::Mate(_) => -MATE_SCORE,
    }
}

/// Ends a game early once the searched scores make its result clear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Adjudicator {
    /// Plies in a row the score has favoured White decisively.
    white_winning: u32,
    /// Plies in a row the score has favoured Black decisively.
    black_winning: u32,
    /// Plies in a row the score has been drawish.
    drawish: u32,
}

impl Adjudicator {
    /// Takes the white-relative score of the latest position and returns the result if it
    /// settles the game: a mate score at once, or a run of decisive or drawish scores.
    fn update(&mut self, white_score: Score, settings: &Settings) -> Option<Outcome> {
        let cp = match white_score {
            Score::Mate(moves) if moves > 0 => return Some(Outcome::WhiteWin),
            Score::Mate(_) => return Some(Outcome::BlackWin),
            Score::Centipawns(cp) => cp,
        };
        let extend = |run: u32, holds: bool| if holds { run + 1 } else { 0 };
        self.white_winning = extend(self.white_winning, cp >= settings.win_score);
        self.black_winning = extend(self.black_winning, cp <= -settings.win_score);
        self.drawish = extend(self.drawish, cp.abs() <= settings.draw_score);
        if self.white_winning >= settings.win_plies {
            Some(Outcome::WhiteWin)
        } else if self.black_winning >= settings.win_plies {
            Some(Outcome::BlackWin)
        } else if self.drawish >= settings.draw_plies {
            Some(Outcome::Draw)
        } else {
            None
        }
    }
}
