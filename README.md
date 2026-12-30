# Mudskipper

Mudskipper is a UCI chess engine written in Rust. It speaks the
[Universal Chess Interface](https://backscattering.de/chess/uci/), so it runs inside any
UCI GUI (Cute Chess, Arena, Banksia, En Croissant) or match runner (fastchess,
cutechess-cli, OpenBench).

It is at an early stage. It sets up positions with `position startpos` or
`position fen <fen>`, optionally followed by `moves ...`, and searches them with `go`,
replying with `info` lines and a `bestmove`. `go` accepts `depth`, `nodes`, `movetime`,
`infinite`, and the clock parameters `wtime`, `btime`, `winc`, `binc` and `movestogo`.
Commands are read on their own thread, so `stop` and `isready` are answered during a
search; other commands sent during a search wait until it ends. The search is an
alpha-beta search with quiescence search and a **Transposition table**, over an NNUE
evaluation: a `(768 → 512)x2 → 1` **Network** embedded in the binary.

It offers these UCI options:

| Option | Type | Default | Effect |
|---|---|---|---|
| `Hash` | spin, 1 to 65536 | 16 | Transposition table size in MB. Setting it clears the table. |
| `Threads` | spin, 1 to 1024 | 1 | Search threads. Workers share the transposition table. Bench and Datagen ignore this setting. |
| `Move Overhead` | spin, 0 to 5000 | 10 | Milliseconds kept back from every move's time, to cover GUI and network lag. |
| `Clear Hash` | button | | Clears the transposition table, as `ucinewgame` also does. |
| `UCI_Chess960` | check | false | Chess960 castling notation, described below. |

It supports **Chess960**: FENs may use **X-FEN** or **Shredder-FEN** castling rights, and
with the `UCI_Chess960` option on, castling moves are read and written as the king taking
its own rook (`e1h1`) rather than as the king's move (`e1g1`). Three non-standard commands
help with debugging:

- `d` prints the current board, its FEN (Shredder-FEN with `UCI_Chess960` on) and its
  Zobrist key.
- `eval` prints the static evaluation of the current position in centipawns, from White's
  point of view.
- `go perft <depth>` prints the **Perft** count below each legal move, then the total.

Run with `bench` as its argument, it runs **Bench** instead of the UCI loop: it searches
a fixed set of 50 positions and prints the total node count, the **Bench signature**, as
its final line, `<nodes> nodes <nps> nps`. `bench <depth>` searches to a depth other than
the default of 13.

```sh
./target/release/mudskipper bench
```

## Building

Mudskipper needs Rust 1.99. The version is pinned in `rust-toolchain.toml`, so `rustup`
installs and selects it automatically. There are no runtime dependencies.

The **Network** is embedded at build time and lives outside this repo, as release assets
of [prozn/mudskipper-networks](https://github.com/prozn/mudskipper-networks).
`network.txt` names the default one. `make net` downloads it with `curl` to
`networks/default.bin` in the git-ignored `networks/` directory, which a build embeds. Run it once before the first `cargo` build, and again whenever `network.txt`
changes:

```sh
make net
cargo build --release
./target/release/mudskipper
```

Or use the Makefile, which fetches the network itself and names the binary with the
`EXE` variable:

```sh
make EXE=mudskipper
./mudskipper
```

To embed another network file, set `EVALFILE` to its path. `cargo` needs an absolute
path; the Makefile accepts a relative one and then fetches nothing. `make
networks/<name>.bin` fetches any other published network:

```sh
make networks/<name>.bin
make EXE=mudskipper-<name> EVALFILE=networks/<name>.bin
```

The Makefile needs GNU make 4.0 or later and `curl`. It runs from `cmd.exe` and
PowerShell as well as from a Unix shell.

A network file of the wrong size for the engine's architecture fails the build.
The build also rejects weights outside the [supported bounds](docs/research/nnue-width.md#bounds).

The default build is portable: it uses only the baseline instruction set for your
target, so the binary runs on any machine of the same architecture.

## Building for SPRT

SPRTs run on Plyforge, which builds both engines itself (see
[CONTRIBUTING.md](CONTRIBUTING.md#plyforge)). To run one locally with fastchess instead, build both engines the same way. Build each one from its own
checkout with `target-cpu=native`, giving each binary a distinct name:

```sh
git switch main          && make EXE=mudskipper-main CPU=native
git switch my-change     && make EXE=mudskipper-dev  CPU=native
```

`CPU=native` adds `-C target-cpu=native` to `RUSTFLAGS`, which on an x86-64 CPU with AVX2
also selects the AVX2 evaluation. A native binary may crash with an illegal instruction on
a different CPU, so never distribute one.

The equivalent without `make`, in a Unix shell, is:

```sh
RUSTFLAGS="-C target-cpu=native" cargo rustc --release --bin mudskipper -- --emit link=mudskipper-dev
```

## Datagen

The `datagen` command plays the engine against itself and writes the games as
**Training data** in viriformat, for training a **Network**. It sits behind the
`datagen` Cargo feature, so a normal build doesn't include it. Build it tuned for the
machine that will run it:

```sh
make EXE=mudskipper-datagen CPU=native FEATURES=datagen
./mudskipper-datagen datagen <threads> <games-or-0> <out-dir> [options]
```

Each thread appends its games to `<out-dir>/<thread>.vf`, so a rerun into the same
directory keeps the earlier data. A game count of `0` runs until a line reading `stop`
arrives on standard input; `stop` also ends a run with a game count early, once each
thread finishes its current game. Progress (games, positions and positions per second)
prints every ten seconds.

For a reproducible plyforge chunk, use one thread and replace the directory argument
with `--out-file <path>`. This creates or truncates the file. Repeating the command
with the same build and seed writes identical viriformat 2.0.1 bytes.

```sh
./mudskipper-datagen datagen 1 100 --out-file chunk.vf --seed 42
```

If 1,000 consecutive openings are rejected for one game, the run exits with an
error. With zero random plies the starting position is checked only once per game.

Both output modes accept the following options after the path.

| Option | Default | Meaning |
| --- | --- | --- |
| `--seed` | clock | Decimal unsigned 64-bit seed |
| `--opening-plies` | `8-9` | Random plies, fixed count or inclusive range |
| `--opening-score` | 1000 | Reject openings above this absolute score in cp |
| `--opening-nodes` | 50000 | Nodes for the opening check |
| `--soft-nodes` | 10000 | Stop starting new search iterations at this node count |
| `--hard-nodes` | 80000 | Maximum nodes per move |
| `--win-score` | 2500 | Minimum advantage in cp for a win |
| `--win-plies` | 4 | Consecutive plies favouring the same side |
| `--draw-score` | 4 | Maximum absolute score in cp for a draw |
| `--draw-plies` | 12 | Consecutive plies within the draw threshold |
| `--hash-mb` | 8 | Transposition table size in MB per thread |

## Tune build

The `tune` Cargo feature builds the **Tune build**, which exposes every **Search
parameter** as a UCI option for **SPSA** tuning on Plyforge. [CONTRIBUTING.md](CONTRIBUTING.md#spsa-tuning)
describes how to build it and run a tune.

## Development

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

The four UCI tests that measure elapsed time are skipped in debug builds. Run them
one at a time in release mode to avoid competition for CPU time.

```sh
cargo test --release --test uci wall_clock_ -- --test-threads=1
```

CI runs these checks on Linux and Windows, with the network fetched by
`make net`. It also checks that `bench` reports
the node count given by the `Bench:` line of the head commit message.
See [CONTRIBUTING.md](CONTRIBUTING.md) for the branch, SPRT and commit message workflow.

The deep **Perft** suite is too slow for CI. Run it by hand in release mode:

```sh
cargo test --release --test perft -- --ignored
```

Criterion benchmarks cover move generation, making moves, perft and [evaluation
throughput](docs/research/nnue-width.md).

```sh
cargo bench
```

## License

Mudskipper is free software, licensed under the GNU General Public License v3.0 or
later. See [LICENSE](LICENSE).
