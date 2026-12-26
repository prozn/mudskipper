# NNUE width: arithmetic, the 256 baseline and the 512 decision

**Decision:** the default width is 512, from [#157](https://github.com/prozn/mudskipper/issues/157).
See [Width 512 against 256](#width-512-against-256). The sections before it describe the
256 baseline as measured for #155.

[Issue #155](https://github.com/prozn/mudskipper/issues/155) prepares for wider
networks. The control uses `gen3-256-mixed`, scale 137 and unchanged search settings.

## Bounds

Each occupied square activates one feature per perspective. A game starts with 32
pieces, but the FEN parser accepts composed positions with all 64 squares occupied.
Incremental updates remove pieces before inserting replacements, so the same bound
covers intermediate sums.

On first use the loader requires `64 × max |feature weight| + max |feature bias| ≤ 32,767`
to keep every accumulator in `i16`. At a maximum weight magnitude of 505, the largest
supported bias magnitude is **447** (`32,767 − 64 × 505`). Smaller weights leave
more room for bias. The control's maximum bias magnitude is 192, giving 32,512.

This check assumes all contributions can reach their maximum with the same sign
in one neuron. A network can therefore satisfy the trainer's clipping limits and
still fail the loader check, even when the maxima occur in different neurons.
The loader also checks the training limit of ±127 for output weights. The output
bias can be any `i16`.

With QA = 255 and QB = 64, clamping makes each activation `v` lie in [0, 255].
The product `v × weight` fits in `i16` (magnitude ≤ 32,385). Multiplying by `v` again
gives at most 8,258,175 in magnitude. The bounds below allow every term to have the
same sign.

| Neurons per perspective | One perspective | Both perspectives |
| ---: | ---: | ---: |
| 256 | 2,114,092,800 | 4,228,185,600 |
| 384 | 3,171,139,200 | 6,342,278,400 |
| 512 | 4,228,185,600 | 8,456,371,200 |

Scalar code sums chunks of up to 256 terms in `i32`, then adds chunks and
perspectives in `i64`. AVX2 uses `vpmullw` and `vpmaddwd` to produce eight pair
sums per vector. At width 512 each lane accumulates 64 terms per perspective.
Adding perspectives gives 128 terms per lane and folding the two halves gives 256.
Widen those four lanes before the final sum. Width 256 can fold once more in `i32`.

Keep both divisions in order and truncate towards zero each time. At width 512 the
combined sum divided by QA has magnitude at most 33,162,240. Adding the bias gives
at most 33,195,008. Multiplication by 137 can reach 4,547,716,096, so scaling also
uses `i64`. Only after dividing by QA × QB does the result narrow to `i32` (at most
278,659 centipawns in magnitude). Search still clamps static evaluations below mate.

## Storage and stack

Each worker owns 129 heap entries (`MAX_PLY + 1`), each with two cache-line-aligned
rows of `i16`. These widths need no alignment padding. Recursive search accesses
entries by reference.

| Width | Bytes per entry | Heap bytes per worker for entries | Negamax | Quiescence |
| ---: | ---: | ---: | ---: | ---: |
| 256 | 1,024 | 132,096 | 3,624 | 2,424 |
| 384 | 1,536 | 198,144 | 3,776 | 2,560 |
| 512 | 2,048 | 264,192 | 3,624 | 2,440 |

The last two columns show bytes reserved by `sub …,%rsp` in the native release
function prologues, excluding saved registers, alignment and callees. Inspect with
`objdump -Cd target/release/mudskipper` and look for `Worker>::negamax` and
`Worker>::quiescence`. The larger temporaries for building a fresh accumulator occur
outside recursion. Bench completed with a 1 MiB stack at all three widths, each with
4,117,612 nodes. This is a smoke test and does not exercise every possible line.

To repeat in a scratch copy, set `HIDDEN` in `src/eval/network.rs` to 384 or 512.
With the control asset in `EVALFILE`, pad each of the 768 feature rows, one bias row
and two output rows with zeros. Preserve the output bias and file padding. This
exercises the wider engine without training or selecting a new network.

```sh
python3 - 512 "$EVALFILE" <<'PY'
from pathlib import Path
import sys
width = int(sys.argv[1])  # Match HIDDEN.
src = Path(sys.argv[2]).read_bytes()
rows = (src[i:i+512] + bytes(2*(width-256)) for i in range(0, 771*512, 512))
Path("wide.bin").write_bytes(b"".join(rows) + src[771*512:])
PY
EVALFILE="$PWD/wide.bin" RUSTFLAGS="-C target-cpu=native" cargo build --release --locked
(ulimit -s 1024 && target/release/mudskipper bench)
```

## Measurements

Before is `4c48729` with the same Criterion harness added. Both builds used rustc
1.99.1 on Linux x86-64 under KVM, AMD Ryzen 9 5900XT, pinned to logical CPU 2
with AVX2 enabled. The asset SHA-256 was
`329e1598bd46db54ea5223fdea9118c343f0a6fc3beab91129acddd2ed015792`.

| Measure | Before | After | Change |
| --- | ---: | ---: | ---: |
| Bench signature, every run | 4,117,612 | 4,117,612 | 0 |
| Median native NPS | 4,575,546 | 4,551,547 | −0.52% |
| Median million evaluations/s | 67.676 | 71.044 | +4.98% |

The NPS difference is small relative to the variation between runs. The isolated
evaluation improvement did not yield a measured search speedup.

Bench ran at default depth 13 with 16 MiB Hash. After one warm-up per build, each
pair ran before then after on the same CPU. The Criterion benchmark times one
`Accumulator::evaluate` on a warm start-position accumulator, excluding construction
and move updates. Each run below uses the central throughput estimate of 50 samples.

| Run | NPS before | NPS after | Million evaluations/s before | Million evaluations/s after |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 4,586,933 | 4,551,547 | 67.414 | 71.044 |
| 2 | 4,573,122 | 4,526,942 | 67.633 | 70.948 |
| 3 | 4,590,216 | 4,586,044 | 67.741 | 71.107 |
| 4 | 4,576,843 | 4,565,789 | 67.679 | 69.918 |
| 5 | 4,591,188 | 4,522,780 | 67.676 | 71.119 |
| 6 | 4,543,922 | 4,432,248 | | |
| 7 | 4,575,546 | 4,536,908 | | |
| 8 | 4,573,229 | 4,609,016 | | |
| 9 | 4,552,488 | 4,576,741 | | |

An initial version separately widened and reduced each AVX2 perspective. It measured
60.24 million evaluations/s against 67.92 before. Combining the bounded lanes first
removes a horizontal reduction and avoids that regression.

### Reproduction

Run in Bash on an AVX2 host. Adjust the CPU number for the machine. Use two clean
source trees and copy the benchmark registration and harness into the baseline.
The only manifest change is the new benchmark target.

```sh
make networks/gen3-256-mixed.bin
export EVALFILE="$PWD/networks/gen3-256-mixed.bin"
sha256sum "$EVALFILE"
export RUSTFLAGS="-C target-cpu=native"
work=$(mktemp -d)
mkdir "$work/before" "$work/after"
git archive 4c48729 | tar -x -C "$work/before"
git archive HEAD | tar -x -C "$work/after"
cp "$work/after/Cargo.toml" "$work/before/"
cp "$work/after/benches/eval.rs" "$work/before/benches/"
for build in before after; do
    (cd "$work/$build" && cargo build --release --locked &&
        cargo bench --locked --bench eval --no-run)
done
# Discard the first pair.
for run in {0..9}; do
    for build in before after; do
        taskset -c 2 "$work/$build/target/release/mudskipper" bench | tail -1
    done
done
for run in {1..5}; do
    for build in before after; do
        exe=$(find "$work/$build/target/release/deps" -name 'eval-*' -type f -executable)
        taskset -c 2 "$exe" --bench --warm-up-time 1 --measurement-time 3 --sample-size 50
    done
done
```

For the arithmetic checks, use the same `EVALFILE` and run both builds. The native
tests also run the scalar implementation against the same `i128` reference.

```sh
RUSTFLAGS="" cargo test --locked --lib eval::
RUSTFLAGS="-C target-cpu=native" cargo test --locked --lib eval::
```

## Width 512 against 256

[PR #159](https://github.com/prozn/mudskipper/pull/159) compared `gen3-512-mixed` with
`gen3-256-mixed` (`0c51412`). Both trained on the same 459,071,791 positions with the same
settings and update count. Scale 137, inputs and search settings were unchanged.

Speed used native builds on the machine described above, with the same benchmarks:

| Measure | 256 | 512 | Change |
| --- | ---: | ---: | ---: |
| Bench signature | 4,117,612 | 3,697,163 | |
| Median native NPS, 9 runs | 4,561,844 | 3,943,813 | −13.5% |
| Median million evaluations/s, 5 runs | 70.97 | 37.71 | −46.9% |
| Network bytes | 394,816 | 789,568 | ×2 |
| Accumulator bytes per worker | 132,096 | 264,192 | ×2 |

Both SPRTs passed at equal clock time with one thread, 16 MB hash and [0, 10] nElo bounds:

| Plyforge | Time control | Elo (95% CI) | nElo (95%) | LLR | Games | W / L / D | Penta (0–2) |
| --- | --- | --- | --- | ---: | ---: | --- | --- |
| [STC #33](https://plyforge.quickmind.co.uk/tests/33) | 8+0.08 | +48.95 [29.59, 68.59] | 83.77 ± 32.1 | 2.99 | 490 | 158 / 88 / 244 | 3, 38, 104, 86, 14 |
| [LTC #34](https://plyforge.quickmind.co.uk/tests/34) | 40+0.4 | +43.86 [26.09, 61.84] | 79.52 ± 31.8 | 2.95 | 530 | 168 / 100 / 262 | 5, 34, 123, 94, 9 |

The wider network gains strength despite its lower NPS, so 512 replaces 256. No matched 384
trial is needed: #157 reserved it for a 512 network that lost too much speed. The paired
fixed-node comparison was not run, so the gain in evaluation quality alone is unmeasured.
