//! Static evaluation of a position by the **Network**.
//!
//! The network is embedded at build time from the file `EVALFILE` names (ADR-0004). The
//! search keeps an [`AccumulatorStack`] updated as it makes moves; [`evaluate`] builds
//! the **Accumulator** from scratch.
//!
//! On first use, the engine checks the embedded network's weight bounds. Output
//! weights must be in −127..=127. For the feature layer, 64 times the largest
//! absolute weight plus the largest absolute bias must be at most 32,767.
//! For example, a largest absolute feature weight of 505 leaves room for a
//! feature bias of at most 447 in magnitude.

mod accumulator;
mod network;
mod screlu;

pub use accumulator::{Accumulator, AccumulatorStack};

use crate::chess::Board;

/// Evaluates `board` in centipawns from the side to move's point of view, building its
/// accumulator from scratch. The score is not clamped, so it may exceed a mate score.
///
/// The network's arithmetic is all integer, so the score is the same on every platform.
///
/// # Panics
///
/// If the embedded network exceeds the [weight bounds](crate::eval).
#[must_use]
pub fn evaluate(board: &Board) -> i32 {
    Accumulator::new(board).evaluate(board.side_to_move())
}

/// Evaluates `board` in centipawns from White's point of view, whoever is to move.
///
/// # Panics
///
/// If the embedded network exceeds the [weight bounds](crate::eval).
#[must_use]
pub fn evaluate_white(board: &Board) -> i32 {
    board.side_to_move().sign() * evaluate(board)
}
