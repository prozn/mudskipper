//! **Training data** by self-play, written in viriformat for bullet to train on.
//!
//! Built only with the `datagen` feature.

mod game;
mod record;
mod rng;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use game::{Settings, play_game};
pub use record::{GameRecord, Outcome};
pub use rng::Rng;

use crate::search::{StopFlag, TranspositionTable};

/// Where to write the generated games.
#[derive(Clone, Copy, Debug)]
pub enum Destination<'a> {
    /// Append to numbered files, one per thread.
    Directory(&'a Path),
    /// Replace a single file for a one-thread run.
    File(&'a Path),
}

/// Options shared by all threads in a run.
#[derive(Clone, Debug)]
pub struct Options {
    /// Base seed, taken from the clock when omitted.
    pub seed: Option<u64>,
    /// Transposition table size per thread in megabytes.
    pub hash_mb: usize,
    /// Settings for each self-play game.
    pub settings: Settings,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            seed: None,
            hash_mb: 8,
            settings: Settings::default(),
        }
    }
}

impl Options {
    fn validate(&self) -> Result<(), &'static str> {
        let settings = &self.settings;
        if settings.opening_plies.is_empty() || settings.opening_score < 0 {
            return Err("invalid opening range or score");
        }
        if settings.opening_nodes == 0
            || settings.soft_nodes == 0
            || settings.soft_nodes > settings.hard_nodes
        {
            return Err("node limits must be positive with soft <= hard");
        }
        if settings.win_score <= 0
            || settings.draw_score < 0
            || settings.win_plies == 0
            || settings.draw_plies == 0
        {
            return Err("invalid adjudication score or ply count");
        }
        if self.hash_mb == 0 || self.hash_mb > isize::MAX as usize / (1024 * 1024) {
            return Err("invalid hash size");
        }
        Ok(())
    }
}

/// A tight opening filter can reject every possible opening. Bound retries by
/// count so that a replay fails at the same point regardless of worker speed.
const MAX_OPENING_ATTEMPTS: usize = 1_000;

/// How often progress is printed.
const REPORT_INTERVAL: Duration = Duration::from_secs(10);

/// How often the progress loop wakes to see whether the threads have finished.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// How many games to play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameLimit {
    /// Play this many games in total, across every thread.
    Games(u64),
    /// Play until the stop flag is raised.
    UntilStopped,
}

/// Plays self-play games on `threads` threads until `limit` is reached or `stop` is
/// raised, writing games to `destination` and progress to `output`.
///
/// A raised `stop` lets each thread finish its current game.
/// Progress lines give games, positions and positions per second, every ten seconds and
/// once at the end.
///
/// # Errors
///
/// Returns an error for invalid options, exhausted opening attempts or output I/O failure.
///
/// # Panics
///
/// Panics if a thread panics.
pub fn run(
    threads: usize,
    limit: GameLimit,
    destination: Destination<'_>,
    options: &Options,
    stop: &StopFlag,
    output: &mut impl Write,
) -> io::Result<()> {
    options
        .validate()
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
    if threads == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected at least one thread",
        ));
    }
    let files = match destination {
        Destination::File(path) => {
            if threads != 1 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--out-file requires one thread",
                ));
            }
            vec![File::create(path)?]
        }
        Destination::Directory(out_dir) => {
            fs::create_dir_all(out_dir)?;
            (0..threads)
                .map(|index| {
                    OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(out_dir.join(format!("{index}.vf")))
                })
                .collect::<io::Result<_>>()?
        }
    };
    let progress = Progress::default();
    let seed = options.seed.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos() as u64)
    });
    writeln!(output, "datagen threads {threads} seed {seed}")?;

    thread::scope(|scope| {
        let handles: Vec<_> = files
            .into_iter()
            .enumerate()
            .map(|(index, file)| {
                let progress = &progress;
                let rng = Rng::for_thread(seed, index);
                scope.spawn(move || {
                    play_games(file, rng, limit, options, stop, progress)
                        .inspect_err(|_| stop.raise())
                })
            })
            .collect();

        let start = Instant::now();
        let mut last_report = start;
        while !handles.iter().all(thread::ScopedJoinHandle::is_finished) {
            thread::sleep(POLL_INTERVAL);
            if last_report.elapsed() >= REPORT_INTERVAL {
                last_report = Instant::now();
                progress.report(start.elapsed(), output)?;
            }
        }
        for handle in handles {
            handle.join().expect("datagen thread panicked")?;
        }
        progress.report(start.elapsed(), output)
    })
}

/// One thread's work: plays games and appends each to `file` until `limit` is reached or
/// `stop` is raised.
fn play_games(
    mut file: File,
    mut rng: Rng,
    limit: GameLimit,
    options: &Options,
    stop: &StopFlag,
    progress: &Progress,
) -> io::Result<()> {
    let tt = TranspositionTable::new(options.hash_mb);
    let mut bytes = Vec::new();
    while !stop.is_raised() && progress.claim_game(limit) {
        let attempts = if options.settings.opening_plies == (0..=0) {
            1
        } else {
            MAX_OPENING_ATTEMPTS
        };
        let played = (0..attempts)
            .take_while(|_| !stop.is_raised())
            .find_map(|_| play_game(&mut rng, &options.settings, &tt));
        let Some((game, outcome)) = played else {
            if stop.is_raised() {
                return Ok(());
            }
            return Err(io::Error::other(format!(
                "no acceptable opening in {attempts} attempts"
            )));
        };
        // One write per game, so that an interrupted run leaves whole games behind.
        bytes.clear();
        game.write(outcome, &mut bytes)?;
        file.write_all(&bytes)?;
        progress.record(game.len());
    }
    Ok(())
}

/// Counters shared by every thread.
#[derive(Debug, Default)]
struct Progress {
    /// Games started, counted against the [`GameLimit`].
    started: AtomicU64,
    /// Games written.
    games: AtomicU64,
    /// Positions written, one per recorded move.
    positions: AtomicU64,
}

impl Progress {
    /// Claims the next game, returning false once `limit` games have been claimed.
    fn claim_game(&self, limit: GameLimit) -> bool {
        match limit {
            GameLimit::UntilStopped => true,
            GameLimit::Games(games) => self.started.fetch_add(1, Ordering::Relaxed) < games,
        }
    }

    /// Counts a written game of `positions` positions.
    fn record(&self, positions: usize) {
        self.games.fetch_add(1, Ordering::Relaxed);
        self.positions
            .fetch_add(positions as u64, Ordering::Relaxed);
    }

    /// Prints the games and positions written so far, and positions per second over
    /// `elapsed`.
    fn report(&self, elapsed: Duration, output: &mut impl Write) -> io::Result<()> {
        let games = self.games.load(Ordering::Relaxed);
        let positions = self.positions.load(Ordering::Relaxed);
        let per_second = positions as f64 / elapsed.as_secs_f64().max(f64::EPSILON);
        writeln!(
            output,
            "games {games} positions {positions} positions/s {per_second:.0} elapsed {}s",
            elapsed.as_secs()
        )?;
        output.flush()
    }
}
