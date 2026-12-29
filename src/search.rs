//! Alpha-beta search.
//!
//! `Workers` owns the engine's search state. Its workers share a table and a stop flag.
//! Bench and Datagen each use a single worker directly.

mod history;
mod ordering;
pub(crate) mod params;
mod reduction;
mod score;
mod stop;
mod time;
mod tt;
mod window;
mod worker;

pub use score::Score;
pub use stop::StopFlag;
pub use time::{Clock, TimeLimit};
pub use tt::TranspositionTable;
pub use worker::{Limits, Report, Worker};
pub(crate) use worker::{SearchUpdate, Workers};

/// Deepest ply the search reaches, counting quiescence search, and the length of the
/// longest principal variation.
const MAX_PLY: usize = 128;
