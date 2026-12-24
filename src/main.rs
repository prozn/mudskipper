//! Mudskipper binary entry point.
//!
//! With no arguments it runs the UCI loop. `bench [depth]` runs **Bench** and exits. With
//! the `datagen` feature, `datagen <threads> <games-or-0> <out> [options]` writes self-play
//! **Training data**. In the **Tune build** (the `tune` feature), `spsa` prints the
//! OpenBench SPSA workload input.

use std::env;
#[cfg(feature = "datagen")]
use std::io::BufRead;
use std::io::{self, BufReader};
#[cfg(feature = "datagen")]
use std::path::Path;
use std::process::ExitCode;
#[cfg(feature = "datagen")]
use std::thread;

#[cfg(feature = "datagen")]
use mudskipper::search::StopFlag;
use mudskipper::tools::bench;
#[cfg(feature = "datagen")]
use mudskipper::tools::datagen;
#[cfg(feature = "tune")]
use mudskipper::tools::spsa;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        [] => mudskipper::uci::run(BufReader::new(io::stdin()), io::stdout().lock()),
        ["bench"] => run_bench(bench::DEFAULT_DEPTH),
        ["bench", depth] => match depth.parse::<u32>() {
            Ok(depth) if depth > 0 => run_bench(depth),
            _ => return usage(&format!("invalid bench depth {depth:?}")),
        },
        #[cfg(feature = "datagen")]
        ["datagen", threads, games, ref rest @ ..] => {
            let Some(threads) = threads.parse::<usize>().ok().filter(|&n| n > 0) else {
                return usage(&format!("invalid datagen thread count {threads:?}"));
            };
            let limit = match games.parse::<u64>() {
                Ok(0) => datagen::GameLimit::UntilStopped,
                Ok(games) => datagen::GameLimit::Games(games),
                Err(_) => return usage(&format!("invalid datagen game count {games:?}")),
            };
            let (destination, flags) = match rest {
                ["--out-file", path, flags @ ..] if !path.starts_with("--") => {
                    (datagen::Destination::File(Path::new(path)), flags)
                }
                [dir, flags @ ..] if !dir.starts_with("--") => {
                    (datagen::Destination::Directory(Path::new(dir)), flags)
                }
                _ => return usage("expected an output directory or --out-file <path>"),
            };
            let options = match datagen_options(flags) {
                Ok(options) => options,
                Err(problem) => return usage(&problem),
            };
            run_datagen(threads, limit, destination, &options)
        }
        #[cfg(feature = "tune")]
        ["spsa"] => spsa::run(&mut io::stdout().lock()),
        _ => return usage(&format!("unexpected arguments {:?}", args.join(" "))),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("mudskipper: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Runs Bench to `depth`, writing to standard output.
fn run_bench(depth: u32) -> io::Result<()> {
    bench::run(depth, &mut io::stdout().lock())
}

#[cfg(feature = "datagen")]
fn datagen_options(mut flags: &[&str]) -> Result<datagen::Options, String> {
    use std::str::FromStr;

    fn parse<T: FromStr>(name: &str, value: &str) -> Result<T, String> {
        value
            .parse()
            .map_err(|_| format!("invalid value for {name}: {value:?}"))
    }

    let mut options = datagen::Options::default();
    let settings = &mut options.settings;
    while let [name, value, rest @ ..] = flags {
        match *name {
            "--seed" => options.seed = Some(parse(name, value)?),
            "--hash-mb" => options.hash_mb = parse(name, value)?,
            "--opening-plies" => {
                let (min, max) = value.split_once('-').unwrap_or((value, value));
                settings.opening_plies = parse(name, min)?..=parse(name, max)?;
            }
            "--opening-score" => settings.opening_score = parse(name, value)?,
            "--opening-nodes" => settings.opening_nodes = parse(name, value)?,
            "--soft-nodes" => settings.soft_nodes = parse(name, value)?,
            "--hard-nodes" => settings.hard_nodes = parse(name, value)?,
            "--win-score" => settings.win_score = parse(name, value)?,
            "--win-plies" => settings.win_plies = parse(name, value)?,
            "--draw-score" => settings.draw_score = parse(name, value)?,
            "--draw-plies" => settings.draw_plies = parse(name, value)?,
            _ => return Err(format!("unknown datagen option {name}")),
        }
        flags = rest;
    }
    if let [name] = flags {
        return Err(format!("missing value for {name}"));
    }
    Ok(options)
}

/// Runs datagen, stopping early when a line reading `stop` arrives on standard input.
#[cfg(feature = "datagen")]
fn run_datagen(
    threads: usize,
    limit: datagen::GameLimit,
    destination: datagen::Destination<'_>,
    options: &datagen::Options,
) -> io::Result<()> {
    let stop = StopFlag::new();
    let listener = stop.clone();
    // Detached: it blocks on standard input, and the process exits when datagen returns.
    // Closed or unreadable input never stops datagen, so it can run in the background.
    thread::spawn(move || {
        let stop_requested = io::stdin()
            .lock()
            .lines()
            .map_while(Result::ok)
            .any(|line| line.trim() == "stop");
        if stop_requested {
            listener.raise();
        }
    });
    datagen::run(
        threads,
        limit,
        destination,
        options,
        &stop,
        &mut io::stdout().lock(),
    )
}

/// Reports a command-line mistake and how to run the engine.
fn usage(problem: &str) -> ExitCode {
    eprintln!("mudskipper: {problem}");
    eprintln!("usage: mudskipper [bench [depth]]");
    #[cfg(feature = "datagen")]
    eprintln!("       mudskipper datagen <threads> <games-or-0> <out-dir> [options]");
    #[cfg(feature = "datagen")]
    eprintln!(
        "       mudskipper datagen 1 <games-or-0> --out-file <path> [--seed <u64>] [options]"
    );
    #[cfg(feature = "tune")]
    eprintln!("       mudskipper spsa");
    ExitCode::FAILURE
}
