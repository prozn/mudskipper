# Multi-threaded search and sharing the network

Research for making `Threads` do something in mudskipper, and for deciding whether threads or processes should share the **Network** in memory. Written 2026-12-29 against mudskipper `e88ec2e` (v0.13.15, `gen3-512-mixed`, Bench 3749559).

Engine claims link to source or commits at the pinned revisions below. Sections 2 to 5 say what sources do. Section 6 is what I measured here. Section 7 reads mudskipper's own code. Section 9 is my recommendation. The decisions below settle it. *Unverified*, *inferred* and *estimate* mark anything weaker than that.

| Source | Commit | What it is |
|---|---|---|
| Stockfish | `2d91746` (2026-12-28) | C++ |
| Viridithas | `1573792` (2026-12-22) | Rust, the main style reference |
| Reckless | `db67fb9` (2026-12-28) | Rust, NUMA-aware |
| akimbo | `f7dd767` (2025-02-07) | Rust, small |
| Carp | `7d5065b` (2025-01-18) | Rust, small |
| Ethereal | `0e47e9b` (2024-06-11) | C |
| Berserk | `d3467ac` (2026-12-28) | C |
| Obsidian | `720614a` (2025-09-27) | C++ |
| Stormphrax | `7ab17a8` (2026-12-15) | C++, NUMA-aware |
| PlentyChess | `f655ee9` (2026-12-27) | C++, NUMA-aware |
| OpenBench | `32e899d` (2026-12-23) | Test framework |
| Stockfish wiki | `e025e47` (2026-12-27) | First-party measurements |

## Decisions

Settled with the maintainer on 2026-12-29. Where they differ from section 9, these stand. **Main worker** and **Helper** are defined in the [glossary](../../GLOSSARY.md); other sections still say "main thread" and "helper thread".

- **Lazy SMP**, started ahead of #131, #132 and #133, which touch the same code.
- **Network as a compile-time static**: a separate issue, landed first. Revisit if a larger network (#138) makes builds too slow.
- **Two parts for the threads:** a refactor with **No functional change**, then `Threads` taking effect in version 0.14.0.
- **Only the main worker obeys limits**, and it raises the stop flag for the helpers. `go depth` ends when it completes the depth. `go nodes` counts every worker and may overshoot by about 1024 nodes a thread. At `Threads=1` both stay exact.
- **Only the main worker reports**: its own depth, seldepth, score and PV, with `nodes` and `nps` totalled over all workers. Its move is the one played.
- **Helpers search as the main worker does**, with no deliberate depth differences. None start for a forced move under #164's rule, or with no legal move.
- **Threads are spawned for each search.** If the OS refuses one, the search goes on with those it has and says so in one `info string`.
- **Setting `Threads`** makes fresh workers, forgetting **History**, and keeps the **Transposition table**. The default stays 1 and the maximum 1024. Each worker keeps its own History.
- **Bench and Datagen games stay single-threaded.**
- **Checks before `Threads` takes effect:** Bench unchanged and Bench NPS within noise at `Threads=1`, with a non-regression **SPRT** if NPS drops measurably; 2 threads against 1 passing `[0, 10]` at STC and LTC with `Hash=32` on both sides; and a fixed 1,000 games of 4 against 1 at STC with `Hash=64` on both sides, to record the gain.
- **CONTRIBUTING** gains a short section on multi-threaded tests in the PR that makes `Threads` take effect: equal `Hash` on both sides, about 16 MB per thread at STC, and when to test with more than one thread.
- **Thread voting** is a low-priority follow-up outside the spec. The gains in section 3 are too small for `[0, 10]` at 4 threads.
- **Left out:** a thread pool, shared History, shared-memory network files, copies per NUMA node and parallel table clearing.

## 1. Summary

- **Approach.** Use Lazy SMP: every thread runs its own full search from the root, and they help each other only through the **Transposition table**. All ten engines read here do this. Mudskipper's table and `Worker` were built for it.
- **Viridithas does share its network.** That belief is right. All threads of one process use one read-only copy, and so do separate Viridithas processes, through a memory-mapped file in the temp directory. It keeps no copy per NUMA node.
- **Mudskipper already shares it between threads.** `NETWORK` is one static per process, so Lazy SMP needs no network work.
- **Sharing between processes is worth little at our size.** The network is 771 KiB; Viridithas's is about 85 MiB and Stockfish's about 139 MiB. Here, with four processes on four vCPUs, shared copies ran **+0.95% ± 0.80** faster than private ones (mean, 95%; median +0.5%). Stockfish reports up to 38% on large machines.
- **There is a free way to get it.** Parsing the network in a `const fn` puts it in the executable's read-only data, which the OS shares between processes. It needs no `unsafe`, no dependency and no shared-memory code. It also ran about **1.7% faster even with one process**, because it removes a `LazyLock` check and pointer hops.
- **Expected gain from threads.** A throwaway prototype gave 1.98, 2.95 and 3.86 times the NPS on 2, 3 and 4 threads, and reached depth 17 in 1/1.29, 1/1.43 and 1/1.68 of the time. In a 200-game match at 50 ms a move, 2 threads beat 1 by **+87 Elo [+60, +115]**.
- **Recommendation.** Do it, in four or five small PRs: the static network, a refactor with **No functional change**, then helper threads with the main thread's move, then thread voting under its own **SPRT**. Leave shared histories, thread pools, NUMA and shared-memory files out.

## 2. Which approach

**Lazy SMP is what every engine here uses.** Carp's source names it ([thread.rs:1–6](https://github.com/dede1751/carp/blob/7d5065bc26dd16002e6581b25abb3decf62ed86c/engine/src/thread.rs#L1-L6)), and Stockfish's threads all run `iterative_deepening()` on their own root ([search.cpp:327–356](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L327-L356)). The rest have the same shape: a stop flag, a shared table and one independent iterative-deepening loop per thread (links in section 3).

**The alternatives split the tree.** YBWC searches a node's first move, then shares its siblings among threads. ABDADA marks positions in the table as being searched so that others defer them; [Weill's 1996 paper](https://doi.org/10.3233/ICG-1996-19102) compares the two on a 32-node machine (abstract only; I could not get the paper). Both need more coordination inside the move loop.

**Why engines moved.** Stockfish replaced YBWC with Lazy SMP in 2015: "It seems this scheme scales better than YBWC for high number of threads" ([ecc5ff6](https://github.com/official-stockfish/Stockfish/commit/ecc5ff6693f116f4a8ae5f5080252f29b279c0a1)). Its tests, Lazy SMP against YBWC:

| Threads | Test | Result |
|---:|---|---|
| 3 | STC non-regression [-3, 1] | LLR −2.95: failed, though the message says "verified" |
| 3 | LTC non-regression [-3, 1] | passed |
| 7 | STC and LTC non-regression | passed |
| 20 | LTC, fixed games | +44.75 ± 7.6 Elo |

So the case at 2 to 4 threads was simplicity, not strength. That is still enough here: no split points, no locks, and the search function does not change.

## 3. How engines do it

### Threads: spawn per search or keep a pool

| Engine | Threads | Source |
|---|---|---|
| akimbo, Carp | `std::thread::scope`, spawned for each `go` | [uci.rs:317–340](https://github.com/jw1912/akimbo/blob/f7dd7677d6ab9a4a76e3769731084894a7f7ae09/src/uci.rs#L317-L340), [thread.rs:364–378](https://github.com/dede1751/carp/blob/7d5065bc26dd16002e6581b25abb3decf62ed86c/engine/src/thread.rs#L364-L378) |
| Ethereal | `pthread_create` for each `go`; the calling thread is the main one | [search.c:210–221](https://github.com/AndyGrant/Ethereal/blob/0e47e9b67f345c75eb965d9fb3e2493b6a11d09a/src/search.c#L210-L221) |
| Viridithas | Persistent since 2025-08 ([46d6c40](https://github.com/cosmobobak/viridithas/commit/46d6c40acca679db564173d6649151b1168f26ab)) | [threadpool.rs](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/threadpool.rs) |
| Reckless | Persistent since 2025-10 | [threadpool.rs:227–322](https://github.com/codedeliveryservice/Reckless/blob/db67fb9bd62cd941d8eb6055e10b8a8a5acc7ee0/src/threadpool.rs#L227-L322) |
| Stockfish, Berserk, Obsidian, Stormphrax, PlentyChess | Persistent, sleeping on a condition variable or barrier | [thread.cpp:48–146](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/thread.cpp#L48-L146), [thread.c:31–131](https://github.com/jhonnold/berserk/blob/d3467ac111667e0c0cc23ba8321e2a0fde281800/src/thread.c#L31-L131), [search.cpp:269–298](https://github.com/Ciekce/Stormphrax/blob/7ab17a8dc8334e870da051a3d05a68ed9e71179b/src/search.cpp#L269-L298) |

The pool's gain is measured only at an extreme. Reckless got **+14.36 ± 8.65** at 4+0.04 with **120 threads**, from a pool and NUMA awareness together ([bc56feb](https://github.com/codedeliveryservice/Reckless/commit/bc56feb688576b274643b64524e9ca558b49ac40)). Both Rust pools need `unsafe`: they transmute a scoped closure to `'static` ([threadpool.rs:302–305](https://github.com/codedeliveryservice/Reckless/blob/db67fb9bd62cd941d8eb6055e10b8a8a5acc7ee0/src/threadpool.rs#L302-L305), [threadpool.rs:83–88](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/threadpool.rs#L83-L88)). `std::thread::scope` lends borrowed data to threads safely and joins them all before it returns ([Rust docs](https://doc.rust-lang.org/std/thread/fn.scope.html)).

### The helper loop

- **Every thread starts at depth 1 and skips nothing** in current Stockfish ([search.cpp:461–465](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L461-L465)), Viridithas ([cda3a0a](https://github.com/cosmobobak/viridithas/commit/cda3a0aaa0fa4fd2843a167fddbd67e652a6ff7a), "Start all threads at depth 1") and Reckless ([search.rs:77–85](https://github.com/codedeliveryservice/Reckless/blob/db67fb9bd62cd941d8eb6055e10b8a8a5acc7ee0/src/search.rs#L77-L85)). Older Stockfish made helpers skip some depths ([1810c4d](https://github.com/official-stockfish/Stockfish/commit/1810c4d758674dc4de288ca782851e52874f8908)); I did not trace when it stopped.
- **Threads diverge on their own**, through timing and each other's table entries. Stockfish adds a little: `threadIdx % 8` widens the aspiration window ([search.cpp:703](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L703)) and odd threads get a slightly different reduction ([search.cpp:1128](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L1128)).
- **Depth limits bind only the main thread** ([search.cpp:462–463](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L462-L463), [search.rs:79–85](https://github.com/codedeliveryservice/Reckless/blob/db67fb9bd62cd941d8eb6055e10b8a8a5acc7ee0/src/search.rs#L79-L85)). Viridithas gives helpers no limits at all ([search.rs:258–262](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/search.rs#L258-L262)).

### Stopping

The usual rule is that **the main thread alone watches the limits, and one shared flag stops everyone**: Stockfish ([search.cpp:879–880](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L879-L880), [search.cpp:2151–2178](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L2151-L2178)), Berserk ([search.c:540](https://github.com/jhonnold/berserk/blob/d3467ac111667e0c0cc23ba8321e2a0fde281800/src/search.c#L540)), Obsidian ([search.cpp:669–674](https://github.com/gab8192/Obsidian/blob/720614a61ed6201037516d555f0bd2f7e5aeae3c/src/search.cpp#L669-L674)), Stormphrax ([search.cpp:615–623](https://github.com/Ciekce/Stormphrax/blob/7ab17a8dc8334e870da051a3d05a68ed9e71179b/src/search.cpp#L615-L623)) and PlentyChess ([search.cpp:442](https://github.com/Yoshie2000/PlentyChess/blob/f655ee9751439fe99698a91d9109779ea759b243/src/search.cpp#L442)). When the main thread finishes for any reason, it raises the flag and joins the helpers ([search.cpp:365–371](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L365-L371), [search.rs:250–256](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/search.rs#L250-L256)).

Two exceptions:

- akimbo gives helpers the same time limit, so any thread can raise the flag ([uci.rs:324–337](https://github.com/jw1912/akimbo/blob/f7dd7677d6ab9a4a76e3769731084894a7f7ae09/src/uci.rs#L324-L337), [search.rs:278–284](https://github.com/jw1912/akimbo/blob/f7dd7677d6ab9a4a76e3769731084894a7f7ae09/src/search.rs#L278-L284)).
- Reckless stops softly once 65% of threads vote to ([search.rs:268–284](https://github.com/codedeliveryservice/Reckless/blob/db67fb9bd62cd941d8eb6055e10b8a8a5acc7ee0/src/search.rs#L268-L284)). That gained +4.48 ± 2.94 at 25+0.25 with 8 threads ([b427f0c](https://github.com/codedeliveryservice/Reckless/commit/b427f0cfc9c93186c7eafa7ec84ca329b2d8d4cd)).

**A race to avoid:** akimbo lowers the stop flag at the top of `go`, which every thread runs ([search.rs:64](https://github.com/jw1912/akimbo/blob/f7dd7677d6ab9a4a76e3769731084894a7f7ae09/src/search.rs#L64)). A late-starting helper could clear a stop already raised (*inferred*). Lower it once, before any thread starts.

### Counting nodes

Nobody increments one shared counter at every node. There are two patterns:

- **One counter per thread, summed when needed**: Stockfish ([thread.cpp:150](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/thread.cpp#L150)), Ethereal ([thread.c:108–119](https://github.com/AndyGrant/Ethereal/blob/0e47e9b67f345c75eb965d9fb3e2493b6a11d09a/src/thread.c#L108-L119), "to avoid true sharing"), Berserk ([thread.c:223–229](https://github.com/jhonnold/berserk/blob/d3467ac111667e0c0cc23ba8321e2a0fde281800/src/thread.c#L223-L229)), and Reckless, with each counter on its own cache line ([thread.rs:73–102](https://github.com/codedeliveryservice/Reckless/blob/db67fb9bd62cd941d8eb6055e10b8a8a5acc7ee0/src/thread.rs#L73-L102)).
- **Local counts flushed to a shared total every 1024 nodes**: Viridithas ([util.rs:44–98](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/util.rs#L44-L98)) and akimbo ([search.rs:278–284](https://github.com/jw1912/akimbo/blob/f7dd7677d6ab9a4a76e3769731084894a7f7ae09/src/search.rs#L278-L284)).

`go nodes` limits the **total** in Stockfish ([search.cpp:2176–2177](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L2176-L2177)), Viridithas ([searchinfo.rs:159–164](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/searchinfo.rs#L159-L164)) and Reckless ([time.rs:80](https://github.com/codedeliveryservice/Reckless/blob/db67fb9bd62cd941d8eb6055e10b8a8a5acc7ee0/src/time.rs#L80)). So do Carp ([clock.rs:210](https://github.com/dede1751/carp/blob/7d5065bc26dd16002e6581b25abb3decf62ed86c/engine/src/clock.rs#L210)), Berserk ([search.c:98](https://github.com/jhonnold/berserk/blob/d3467ac111667e0c0cc23ba8321e2a0fde281800/src/search.c#L98)) and Obsidian ([search.cpp:1419](https://github.com/gab8192/Obsidian/blob/720614a61ed6201037516d555f0bd2f7e5aeae3c/src/search.cpp#L1419)). Ethereal gives each thread an equal share ([timeman.c:122–124](https://github.com/AndyGrant/Ethereal/blob/0e47e9b67f345c75eb965d9fb3e2493b6a11d09a/src/timeman.c#L122-L124)); Stormphrax ([search.cpp:619](https://github.com/Ciekce/Stormphrax/blob/7ab17a8dc8334e870da051a3d05a68ed9e71179b/src/search.cpp#L619)) and PlentyChess ([search.cpp:1708](https://github.com/Yoshie2000/PlentyChess/blob/f655ee9751439fe99698a91d9109779ea759b243/src/search.cpp#L1708)) test each thread's own count; akimbo limits only the main thread ([uci.rs:315–339](https://github.com/jw1912/akimbo/blob/f7dd7677d6ab9a4a76e3769731084894a7f7ae09/src/uci.rs#L315-L339)).

### Choosing the move

| Policy | Engines |
|---|---|
| Main thread's move | akimbo ([uci.rs:319–321](https://github.com/jw1912/akimbo/blob/f7dd7677d6ab9a4a76e3769731084894a7f7ae09/src/uci.rs#L319-L321)) |
| Best by depth and score | Ethereal ([search.c:56–97](https://github.com/AndyGrant/Ethereal/blob/0e47e9b67f345c75eb965d9fb3e2493b6a11d09a/src/search.c#L56-L97)) |
| Most common move among threads at the greatest depth | Carp ([thread.rs:380–402](https://github.com/dede1751/carp/blob/7d5065bc26dd16002e6581b25abb3decf62ed86c/engine/src/thread.rs#L380-L402)) |
| Vote weighted by (score − worst score + constant) × depth | Stockfish ([thread.cpp:333–382](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/thread.cpp#L333-L382)), Viridithas ([search.rs:1968–2050](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/search.rs#L1968-L2050)), Stormphrax ([search.cpp:1780–1895](https://github.com/Ciekce/Stormphrax/blob/7ab17a8dc8334e870da051a3d05a68ed9e71179b/src/search.cpp#L1780-L1895)), Obsidian ([search.cpp:1489–1525](https://github.com/gab8192/Obsidian/blob/720614a61ed6201037516d555f0bd2f7e5aeae3c/src/search.cpp#L1489-L1525)), PlentyChess ([search.cpp:1578–1630](https://github.com/Yoshie2000/PlentyChess/blob/f655ee9751439fe99698a91d9109779ea759b243/src/search.cpp#L1578-L1630)); Berserk's weight has no constant ([search.c:115–117](https://github.com/jhonnold/berserk/blob/d3467ac111667e0c0cc23ba8321e2a0fde281800/src/search.c#L115-L117)) |

Voting engines handle mate scores separately. Stockfish skips voting when a depth limit is set ([search.cpp:383–384](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L383-L384)).

Voting is worth little at few threads:

| Engine | Threads | Time control | Elo |
|---|---:|---|---|
| Reckless ([867dc4f](https://github.com/codedeliveryservice/Reckless/commit/867dc4f29b180dd7369575ab370367d2a16a09bf)) | 8 | 4+0.04 | +11.63 ± 5.86 |
| Stockfish, 2018 ([d96c1c3](https://github.com/official-stockfish/Stockfish/commit/d96c1c32a2fa109e7cc6cd07f6029cd13977121e)) | 4 | 5+0.05 | +6.11 [1.26, 10.89] |
| same | 4 | 20+0.02 | +0.48 [−1.98, 3.10], failed |
| same | 8 | 20+0.02 | +1.92 [−0.29, 3.94] |

### Output

Only the main thread prints. It gives its own depth, score and PV with everyone's nodes ([search.cpp:2339–2344](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L2339-L2344), [search.rs:430](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/search.rs#L430)). Stockfish's `seldepth` is the printed thread's own. If voting picks another thread, Stockfish prints that thread's PV before `bestmove` ([search.cpp:393–395](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L393-L395)).

### Transposition table

- **Ageing happens once per `go`**, never per thread: [search.cpp:340](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/search.cpp#L340), [threadpool.rs:87](https://github.com/codedeliveryservice/Reckless/blob/db67fb9bd62cd941d8eb6055e10b8a8a5acc7ee0/src/threadpool.rs#L87), [uci.rs:305](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/uci.rs#L305), [search.c:202](https://github.com/AndyGrant/Ethereal/blob/0e47e9b67f345c75eb965d9fb3e2493b6a11d09a/src/search.c#L202).
- **Clearing is split among threads** in Stockfish ([tt.cpp:208–238](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/tt.cpp#L208-L238)), Viridithas ([transpositiontable.rs:49–75](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/transpositiontable.rs#L49-L75)), Berserk and Obsidian ([tt.cpp:19–37](https://github.com/gab8192/Obsidian/blob/720614a61ed6201037516d555f0bd2f7e5aeae3c/src/tt.cpp#L19-L37)).
- **Prefetching** needs no change for threads.
- **Moves from the table are checked before use.** Viridithas treats an illegal one as a miss ([search.rs:561–576](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/search.rs#L561-L576)).

### What each thread owns

Each thread owns its board or accumulator stack, search stack, PV table, killers, move-ordering histories and node counter. `Threads` rebuilds that data; `ucinewgame` clears it ([thread.cpp:158–268](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/thread.cpp#L158-L268), [threadpool.rs:49–81](https://github.com/codedeliveryservice/Reckless/blob/db67fb9bd62cd941d8eb6055e10b8a8a5acc7ee0/src/threadpool.rs#L49-L81)).

The one thing engines have begun to share is **correction history**, which mudskipper does not have (#132):

| Engine | Change | Result |
|---|---|---|
| Stockfish ([1a67ccc](https://github.com/official-stockfish/Stockfish/commit/1a67ccc72ef2e3c06e9c905a793a14416d53643f), 2025-12) | One per NUMA node, racy updates | Passed at 8, 64 and 256 threads |
| Reckless ([d5c8486](https://github.com/codedeliveryservice/Reckless/commit/d5c848630da47289e537526b15264f965ccb7531), 2026-01) | One per NUMA node | +8.56 ± 4.41 (5+0.05) and +6.07 ± 3.87 (20+0.2) at 8 threads; −1.99 ± 1.77 at 1 thread |
| Viridithas ([b640668](https://github.com/cosmobobak/viridithas/commit/b640668fde92891a728cf6564aed58c782b3251d)) | Shared, 2025-12 | Reverted two weeks later ([3835c0c](https://github.com/cosmobobak/viridithas/commit/3835c0c656187fc53317b87f1d46b70c3a285116)); no reason given |
| Stormphrax, PlentyChess, Berserk | Shared in 2026 | No numbers in the commits |

Stockfish lost 40% of NPS at 256 threads when one table served every NUMA node. It later shared **pawn history** too ([969285f](https://github.com/official-stockfish/Stockfish/commit/969285fa5dff3c8367784758627cde732a886727)). No engine here shares its main quiet history; akimbo copies the main thread's to each helper at each search ([uci.rs:326–331](https://github.com/jw1912/akimbo/blob/f7dd7677d6ab9a4a76e3769731084894a7f7ae09/src/uci.rs#L326-L331)).

## 4. How engines share the network

Four separate things get called "sharing":

| Engine | (a) Threads in one process | (b) Processes | (c) Copy per NUMA node | (d) Huge pages |
|---|---|---|---|---|
| **Viridithas** | yes | yes, mapped temp file | no | yes, Linux |
| **Stockfish** | yes | yes, shared memory | yes | yes |
| Reckless | yes | yes, in the executable (one node) | yes, private | no |
| PlentyChess | yes | yes, in the executable (one node) | yes, private | on the copies |
| Stormphrax | yes | if uncompressed and built without libnuma | yes, private | not checked |
| akimbo, Carp | yes | yes, in the executable | no | no |
| Berserk, Obsidian | yes | no, copied at startup | no | not checked |
| **Mudskipper today** | yes | no, parsed to the heap | no | no |

I did not check Ethereal's network. "In the executable" is the simple mechanism. If the weights are used straight from the binary's read-only data, every process running that file maps the same physical pages. The OS does this for any file mapping that nobody writes to; Linux describes `MAP_PRIVATE` as copy-on-write ([mmap(2)](https://man7.org/linux/man-pages/man2/mmap.2.html)). Section 6 confirms it for mudskipper. akimbo, Carp and Reckless get there by transmuting `include_bytes!` ([network.rs:17–18](https://github.com/jw1912/akimbo/blob/f7dd7677d6ab9a4a76e3769731084894a7f7ae09/src/network.rs#L17-L18), [mod.rs:44](https://github.com/dede1751/carp/blob/7d5065bc26dd16002e6581b25abb3decf62ed86c/chess/src/nnue/mod.rs#L44), [nnue.rs:369–373](https://github.com/codedeliveryservice/Reckless/blob/db67fb9bd62cd941d8eb6055e10b8a8a5acc7ee0/src/nnue.rs#L369-L373)), PlentyChess by casting ([nnue.cpp:40–57](https://github.com/Yoshie2000/PlentyChess/blob/f655ee9751439fe99698a91d9109779ea759b243/src/nnue.cpp#L40-L57)).

### Viridithas

1. **Threads.** `decompress_and_alloc` returns a `&'static NNUEParams` held in a static, and every thread's data stores that reference ([network.rs:794–843](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/nnue/network.rs#L794-L843), [threadlocal.rs:62](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/threadlocal.rs#L62)).
2. **Processes.** The embedded network is compressed and its rows are reordered for the CPU, so it can't be used from the binary. The first process writes the finished weights to `viridithas-shared-network-weights-v2-<arch>-<os>-<simd>-<checksum>.bin` in the temp directory, under a temporary name, then renames it. Later processes find the file and map it read-only ([network.rs:844–1019](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/nnue/network.rs#L844-L1019)).
3. **Why.** The commit that added it is titled "Use `mmap` to share weights between multiple processes of Viridithas" ([a246987](https://github.com/cosmobobak/viridithas/commit/a2469878755daccce8dcc0eb69e97ece7a9ccbc6), 2024-12-24). It gives no Elo or NPS.
4. **Huge pages.** Added 2026-10 with `MADV_HUGEPAGE` and `MADV_COLLAPSE`, best effort, Linux only ([87b8a37](https://github.com/cosmobobak/viridithas/commit/87b8a37ac922d1bc5a2a47f36e1b98019cf7f234), [network.rs:1064–1079](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/nnue/network.rs#L1064-L1079)).
5. **Failure.** There is **no private fallback**: an error stops startup ([uci.rs:82](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/uci.rs#L82)). A mapped file is checked for length and alignment, not content, and is never deleted. A process waits while a `.tmp` file for the same weights exists ([network.rs:1021–1051](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/nnue/network.rs#L1021-L1051)), so one left by a killed process would block later starts (*inferred*).
6. **Cost.** `unsafe` for the map and the cast, plus `memmap2`, `fxhash`, `libc` and `windows-sys` ([Cargo.toml:59–85](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/Cargo.toml#L59-L85)).

There is no NUMA code in the repository.

### Stockfish

The network is a `LazyNumaReplicatedSystemWide<Network>` ([engine.h:134](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/engine.h#L134)). Each NUMA node in use gets one copy, and all Stockfish processes with the same content, executable path and node share it ([shm.h:511–608](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/shm.h#L511-L608), [numa.h:1476–1559](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/numa.h#L1476-L1559)).

- **Linux, BSD, macOS:** `memfd_create`, with the descriptor passed over Unix sockets in `/tmp` ([shm_unix.h:146–203](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/shm_unix.h#L146-L203)).
- **Windows:** a named file mapping, trying large pages first ([shm.h:272–377](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/shm.h#L272-L377)).
- **Failure:** falls back to a private allocation ([shm.h:464–507](https://github.com/official-stockfish/Stockfish/blob/2d917461dfcfd24d128fab9c13b36e981d1b1cd7/src/shm.h#L464-L507)).

The first version, in 2025, used `/dev/shm`. It was redesigned nine months later ([fd3c762](https://github.com/official-stockfish/Stockfish/commit/fd3c762f6dabfafb6c4f6040989698cdedda1e4e)) because of limited `/dev/shm` space, races, and files left behind after `SIGKILL`, which OpenBench uses. **This is a lot of code to get right**; the original commit says so itself.

## 5. Published benefit of sharing

| Measurement | Conditions | Result |
|---|---|---|
| Stockfish shared memory ([69a01b8](https://github.com/official-stockfish/Stockfish/commit/69a01b88f35db2a5003d42116f573207ca5c275b)) | Many-core machine, many 1-thread games, network O(150 MB) | NPS up to +38%; +24.8 ± 1.9 Elo |
| same | Same machine, 8 threads a side | +5.2 ± 3.5 Elo |
| same | Fishtest's mix of machines, STC, 60,000 games | +4.69 ± 1.4 Elo |
| same | One process | No gain; 1–2% slower where large pages are unavailable |
| Fishtest #2077 ([issue](https://github.com/official-stockfish/fishtest/issues/2077)), Stockfish 16.1 | Ryzen 9 7950X, one memory stick: 1 process → 32 | NPS per process 1,869,666 → 332,322 |
| same, Monty (smaller footprint) | Same machine | 685,668 → 365,731 |
| Stockfish huge pages for the shared network ([6a50807](https://github.com/official-stockfish/Stockfish/commit/6a50807e01773951e727d897cdd3549e8e4249ce)) | | +0.52% NPS |
| Reckless NUMA copies ([2889b28](https://github.com/codedeliveryservice/Reckless/commit/2889b28fa66c6a6efd50aa3ee8bbf58165855c5b)) | 1 thread, non-regression | +1.59 ± 2.06 Elo |

Stockfish says who gains: the change "doesn't benefit a user running a single process"; it helps when "multiple games run concurrently, or multiple positions are analyzed in parallel". It credits [Monty PR #62](https://github.com/official-monty/Monty/pull/62) for the idea and cites measurements on Torch in a PDF whose text I could not extract.

**No source measures sharing for a network near 1 MB.**

## 6. What it is worth at mudskipper's size

### Sizes

| Engine | In memory | Times mudskipper |
|---|---:|---:|
| Mudskipper `gen3-512-mixed` | 789,568 B (771 KiB) | 1 |
| Carp | 1,579,072 B (1.5 MiB) | 2 |
| akimbo | ≈ 6 MiB (768 × 4 × 1024 × `i16`) | 8 |
| Berserk | ≈ 43 MiB | 58 |
| Reckless | ≈ 60 MiB | 80 |
| PlentyChess | ≈ 81 MiB | 107 |
| Viridithas | ≈ 85 MiB | 113 |
| Stockfish, July 2025 | 146,062,212 B (139 MiB, [PR #6173](https://github.com/official-stockfish/Stockfish/pull/6173)) | 185 |

The approximate sizes are my arithmetic for the input layer, which is nearly all of each network. Viridithas, for example, is 704 × 16 × 1024 × 2 B + 64,368 × 1024 × 1 B ([network.rs:210–220](https://github.com/cosmobobak/viridithas/blob/1573792cc67b324a48296aa3b325e4e0c9374912/src/nnue/network.rs#L210-L220)).

### Cache arithmetic (*estimate*)

This VM's host CPU reports as a Ryzen 9 5900XT: 16 cores, 8 MB of L2 (512 KB a core) and 64 MB of L3 ([AMD](https://www.amd.com/en/products/processors/desktops/ryzen/5000-series/amd-ryzen-9-5900xt.html)). The L3 is two 32 MB halves of eight cores each (secondary sources). I assume the 16-core test box is similar; please check.

- **The whole network** doesn't fit in one core's L2, but is 2.4% of one L3 half.
- **The hot part does fit in L2.** Counting rows used by incremental updates in Bench, a search touched 442 of the 768 rows on average (at most 668). 36 rows took half the accesses, **144 rows (144 KiB) took 90%**, and 275 rows took 99%.
- **On the test box**, 14 games mean 14 processes thinking at once. Their private copies are 10.5 MiB, or about 5.3 MiB per L3 half. Shared copies are at most 1.5 MiB per half, because the two sides of an SPRT are different binaries. Saving about 4 MiB of 32 matters a little. Fourteen copies of Stockfish's network are 1.9 GiB, which is a different problem.
- **What else competes:** each worker has 258 KiB of accumulators, and each process a 16 MB transposition table with random access. Fourteen tables are 224 MB, far beyond the L3 whatever the network does.

### Measurements

**Conditions.** KVM VM with 4 vCPUs on that host, one NUMA node, Linux 7.0.0-48, rustc 1.99.1, load about 1 to 2 from other services. Native release builds of a copy of `e88ec2e`, one process per vCPU by `taskset`, configuration order shuffled every round. Every run gave 3,749,559 nodes, so the Bench signature never changed.

```sh
RUSTFLAGS="-C target-cpu=native" cargo build --release --locked --bin mudskipper
taskset -c $((i % 4)) ./mudskipper bench 13    # i = 0..n-1, started together
```

**NPS per process as processes are added**, current code, 10 rounds:

| Processes | Median NPS each | Against 1 |
|---:|---:|---:|
| 1 | 3,924,734 | |
| 2 | 3,821,256 | −2.6% |
| 3 | 3,698,709 | −5.8% |
| 4 | 3,593,574 | −8.4% |

**Shared against private copies.** One binary with the network in read-only data, run normally or with every network page rewritten at startup to force a private copy. Code and addresses are the same, so only sharing differs.

| Processes | Rounds | Shared against private (mean, 95%) | Median |
|---:|---:|---:|---:|
| 1 (control) | 14 | +0.35% ± 0.51 | |
| 4 | 38 | **+0.95% ± 0.80** | +0.48% |
| 8 (2 per vCPU) | 9 | +0.69% ± 0.35 | |

`/proc/<pid>/smaps` confirmed the setup: 12–16 kB of private dirty pages in that mapping when shared, 784 kB when private.

**Static network against today's `LazyLock` and heap**, paired:

| Processes | Rounds | Static against today |
|---:|---:|---:|
| 1 | 10 | **+1.74% ± 0.71** |
| 4 | 10 | +1.55% ± 1.06 |

So of the 8.4% lost at four processes, sharing recovers about one point. Most of the loss is something else, such as clock speed or the transposition tables; I did not separate them.

**Alignment and byte order.** The static version keeps `Row`'s 64-byte alignment and still reads values with `i16::from_le_bytes`, so it is correct on big-endian targets. A transmute would not be.

### What this can't tell you

- **The 16-core box.** Four vCPUs, unpinned on the host, can't show 14 games, two L3 halves, or full memory load.
- **Real games.** All my processes ran the same positions in step, which favours sharing. In games they differ, and only one side thinks at a time.
- **Elo.** Stockfish's own rule is 2.10 Elo per 1% speed at STC ([Useful data](https://github.com/official-stockfish/Stockfish/wiki/Useful-data/e025e477825de550cf7b4f53dcba7d7fd91e6d8f)). On that slope 0.5–1% is 1–2 Elo against an engine that doesn't share (*estimate*).

### Who benefits

- **Many processes** (SPRTs, **SPSA** runs, tournaments): a small speed gain. **An SPRT's result barely changes**, since both sides get it.
- **One multi-threaded engine:** nothing. Its threads already share.
- **Datagen:** nothing. It runs many threads in one process.

## 7. What must change in mudskipper

### Already right

- **The table is safe under concurrent writes.** Each slot is two relaxed atomics with the key XORed with the data, so a torn pair fails the key check ([tt.rs](../../src/search/tt.rs#L107-L118), lines 107–118). Two threads can store one position twice or overwrite each other, which wastes a slot and nothing more.
- **Nothing assumes a stable entry.** A node probes once and passes that value around ([worker.rs](../../src/search/worker.rs#L310-L318), 310–318 and 576–587).
- **Nothing assumes a legal table move.** `tt_move` filters by `is_pseudo_legal` (989–993) and the move loops check `is_legal` (336, 615).
- **The PV comes from `PvTable`**, not the transposition table.
- **Search parameters and reductions** are read-only during a search. The Tune build's mutex is taken only at the start of one.
- **Tested:** the prototype ran 4 threads with debug assertions and overflow checks over the 50 Bench positions, on a one-bucket table (depth 11) and a 1 MB table (depth 12). No panics.

### Must change

| Where | Now | Change |
|---|---|---|
| [worker.rs](../../src/search/worker.rs#L157-L216) 164 | `search` starts a new table generation | N workers would age the table N times. Do it once per `go`. Keep `Worker::search` doing it for Bench and datagen, and add an inner entry point for helpers |
| worker.rs 157–216 | Returns only `Option<Move>` | Fine for the main thread's move. Voting also needs score and depth |
| worker.rs 180–184 | Forced-reply rule (#164) sets depth 1 | Start no helpers in this case, or when there is no legal move |
| worker.rs 690–699 | Node limit checked against own nodes at every node | With one thread, keep exactly that. With helpers, the main thread checks the total |
| worker.rs 703–710 | Soft limits use own nodes, time and stability | Main thread only. No change to time management |
| worker.rs 206, 213 | `Report.nodes` is own nodes | Report the total. `seldepth` stays the main thread's |
| worker.rs 720 | `nodes: u64` | Keep it. Also publish to a per-worker atomic on its own cache line every `CHECK_INTERVAL` (1024) nodes |
| [uci.rs](../../src/uci.rs#L143) 143, 338–341 | One `Arc<Mutex<Worker>>` | Hold the set of workers behind the same mutex |
| uci.rs 347–382 | The search thread runs one worker | The same thread becomes the main one and spawns helpers in `thread::scope`. When its search ends it raises the stop flag, and the scope joins the helpers |
| uci.rs 283–288 | `Threads` returns `Stored` | A new `Applied` variant that rebuilds the workers and keeps the table |
| [options.rs](../../src/uci/options.rs#L66-L72) 66–72, 98–99; README 22; [search.rs](../../src/search.rs#L1-L5) 1–5 | "Only one is used for now" | Update |
| [tt.rs](../../src/search/tt.rs#L231-L249) 231–249 | One thread allocates and clears | Optional; see below |

### Details that matter

- **Raising the stop flag from the search thread is safe.** `start_search` lowers it before the next search (354), and the scope has joined the helpers before `SearchDone` is sent. `go infinite` holds `bestmove` through `wait_for_stop`, not the flag, so a search that reaches the maximum depth still waits for `stop`.
- **There is no start-up race.** A worker ignores the flag until depth 1 is done, so a helper that starts late does one tiny iteration and exits.
- **`go nodes N`** should mean total nodes, as in Stockfish. With helpers it will overshoot by up to about 1024 per thread. `go depth N` binds the main thread. Neither is deterministic above one thread.
- **There is no node-share rule to adapt.** #142 failed its SPRT and was closed. #143 depends on it.
- **There is no ponder or `searchmoves`** to handle.
- **Bench and datagen** build their own `Worker` and must keep calling it directly: one thread, one table, the same Bench signature.
- **Memory per extra worker** is about 0.3 MiB: 258 KiB of accumulators, 25 KiB of History, and small arrays.
- **Table clearing is fast enough for now.** Clearing 1 GB took about 57 ms and resizing to 1 GB about 0.5 s here, through UCI. It matters at tens of GB.

### Existing notes that are out of date

- [nnue-inference.md](nnue-inference.md) recommends N = 256, SCALE 400 and heap parsing. The first two are superseded (512, 137). This note proposes replacing the third.
- [search-tuning.md](search-tuning.md) assumes 20 concurrent games; the test box now runs 14 threads.

## 8. Expected gain and how to test it

### Published scaling

| Source | Threads | Conditions | Result |
|---|---:|---|---|
| Stockfish wiki, "older" | 8 against 1 | 10+0.1 | +327.36 ± 14.59 Elo |
| same | 8 against 1 with 8× time | 10+0.1 against 80+0.8 | −66.00 ± 7.15, so "about 83% scaling efficiency" |
| same | 8 against 1 | 60+0.6 | +178.6 ± 14.0; 8× time gives +217.9, "roughly 82%" |
| same | 64 | 240M+2.4M nodes a game | about 50% efficient; better with more nodes |

All from [Useful data](https://github.com/official-stockfish/Stockfish/wiki/Useful-data/e025e477825de550cf7b4f53dcba7d7fd91e6d8f). **I found no first-party Elo figures for 2 or 4 threads** at these engines.

### The prototype here

About 30 lines of coordinator in a scratch copy: `thread::scope`, shared table and stop flag, unlimited helpers, one ageing per search, the main thread's move. Bench unchanged. The 50 Bench positions to depth 17, 64 MB table, fresh workers each, 5 interleaved rounds:

| Threads | NPS | NPS ratio (range) | Nodes | Time to depth 17: speedup (range) |
|---:|---:|---|---:|---|
| 1 | 3,560,355 | 1 | 18.2M | 1 |
| 2 | 7,061,158 | 1.98 (1.94–2.01) | ×1.54 | 1.29 (1.23–1.38) |
| 3 | 10,491,967 | 2.95 (2.89–2.99) | ×2.05 | 1.43 (1.28–1.59) |
| 4 | 13,753,342 | 3.86 (3.75–3.91) | ×2.29 | 1.68 (1.64–1.79) |

**Both measures are proxies.** NPS only shows that threads don't get in each other's way. Time to depth understates Lazy SMP if helpers also make each depth stronger, and these searches average only 0.1 s. Elo is the real measure.

**A quick match, 2 threads against 1.** 50 ms a move, 100 pairs from random 8-ply openings that a 20,000-node search scored within 120 centipawns, two games at once on this VM. The prototype's own runner adjudicated wins at 1,000 centipawns.

| W / L / D | Pentanomial (0–2) | Elo (95%) | Mean depth |
|---|---|---|---|
| 73 / 24 / 103 | 1, 9, 35, 50, 5 | **+86.9 [+59.5, +115.3]** | 18.6 against 17.7 |

Read it as "clearly works", not as a rating: the games are very fast, the openings and adjudication are not the project's, and the 2-thread side had 32 MB of table against 16 MB.

**Spawning is cheap.** A depth-1 search took about 27 µs with one thread, 66 µs with two and 139 µs with four, so each helper costs about 40 µs per `go`. That is small next to the 80 ms increment at STC.

### How to test

1. **No regression at `Threads=1`.** The refactor should leave Bench unchanged. Run Bench NPS, and a non-regression SPRT at STC if NPS moves by more than noise.
2. **`Threads=2` against `Threads=1`**, same binary, same `Hash` on both sides (32 MB). The gain should be large, so a gainer SPRT will only say "yes" quickly. Play **a fixed 500 to 1,000 games** instead, for a usable Elo figure. Repeat at 4 threads.
3. **Later threading changes** (voting, shared tables): equal threads on both sides, normal gainer bounds.

**Concurrency.** OpenBench divides its worker threads by the larger side's `Threads`, and first halves them for unequal sides if the worker uses hyperthreads ([get_workload.py:324–353](https://github.com/AndyGrant/OpenBench/blob/32e899ddfba4e014ea36a13c1c8e2b1960308df2/OpenBench/workloads/get_workload.py#L324-L353)). With 14 threads:

| Test | Games at once | Games an hour at 8+0.08 (*estimate*) | 1,000 games |
|---|---:|---:|---:|
| 1 against 1 | 14 | 2,520 | 24 min |
| 2 against 1 | 7 | 1,260 | 48 min |
| 4 against 1 or 4 | 3 | 540 | 1 h 51 min |
| 8 against 1 or 8 | 1 | 180 | 5 h 33 min |

This assumes about 20 s a game, the figure search-tuning.md uses. A voting SPRT that needs 7,000 games would take about 13 hours at 4 threads.

**Plyforge**, checked in its source at `98631b6`, needs no manual setting. It divides a worker's threads by the larger side's `Threads` (`concurrency` in `server/src/plyforge/eligibility.py`), a worker uses one CPU per physical core by default, and games are pinned to CPUs only when both sides have one thread (`worker/src/plyforge_worker/games.py`). It takes separate `Threads` and `Hash` for each side, and has fixed-games tests. 64 cloud vCPUs that are hyperthreads therefore play as 32 threads.

**Hash.** Keep about 16 MB per thread at STC and give both sides the same. Reckless uses 256 MB for 8 threads at 5+0.05, and the Stockfish FAQ 64 MB per thread at 60+0.6 ([FAQ](https://github.com/official-stockfish/Stockfish/wiki/Stockfish-FAQ/e025e477825de550cf7b4f53dcba7d7fd91e6d8f)).

## 9. Recommendation

**Do it.** Even the simplest version gained about +87 Elo at 2 threads in a quick match. The code is ready for it and the change is small. It gives nothing in `Threads=1` rating lists or in the current SPRTs, so its priority depends on where you want strength.

### Stages

Each is one PR.

1. **Network as a const-parsed static.** Turn `Network::parse` into a `const fn` that fills plain arrays, and make `NETWORK` a plain `static`. **No functional change**, no `unsafe`, no dependency, so no ADR-0005 amendment. About +1.7% NPS here, and it shares the network between processes. Independent of the rest.
   - Costs: build time went from 7.8 to 11.7 s, and rustc's `long_running_const_eval` lint must be allowed ([its docs](https://doc.rust-lang.org/rustc/lints/listing/deny-by-default.html) say that is safe for a computation that is just long).
   - The tests that parse bad networks at run time need care: the struct is now 771 KiB by value.
2. **Prepare the search. No functional change.** Move the generation bump to the caller, add the total-nodes counter, and put a type that owns the workers behind the UCI mutex, still with one worker.
3. **Helper threads.** `Threads` takes effect: scoped threads for each `go`, main-thread limits, the main thread's move. Test as above. Add tests for `stop`, `go infinite`, a forced move, mate and stalemate at `Threads=4`, and for Bench ignoring `Threads`.
4. **Thread voting**, with its own SPRT at 4 threads. Drop it if it doesn't pass. (Moved out of the spec; see [Decisions](#decisions).)
5. **Only if needed:** parallel table clearing.

**Spawn per search rather than a pool.** It keeps the code safe and dependency-free. Workers persist between searches either way, so History is kept. Spawning cost about 40 µs per helper here (section 8), so reconsider only for dozens of threads.

**Keep every History per thread.** Revisit when correction history lands (#132): that is the table with evidence for sharing, and only at 8 threads and up.

### Sharing the network

- **Between threads:** already done.
- **Between processes:** now, but only as a side effect of stage 1.
- **Shared-memory files, `memfd` or a mapped temp file:** no. They add `unsafe`, dependencies, platform code and failure modes for a gain stage 1 already delivers.
- **Copies per NUMA node:** no. A desktop CPU is normally one node.

Look again if:

- the network must be transformed at startup (compressed, or reordered for SIMD), so it can't be used from the binary;
- it grows past about 4 MB, for example with king buckets, and Bench at 14 processes shows a per-process NPS drop that sharing would explain;
- const parsing makes builds too slow;
- someone runs mudskipper on a multi-socket machine.

One check only you can run: Bench at 1, 7 and 14 processes on the test box, stage 1 against `main`.

## 10. Not established

- Elo for 2 or 4 threads from a first-party source.
- Anything about the 16-core box: its cache layout or its NPS at 14 processes.
- Why Viridithas reverted shared correction history.
- What sharing gained Viridithas, Monty, Stormphrax or PlentyChess: their commits give no usable numbers.
- YBWC and ABDADA compared with Lazy SMP on current engines: nothing first-party after 2015.

## 11. Sources

Engines, at the commits in the table above: [Stockfish](https://github.com/official-stockfish/Stockfish), [Viridithas](https://github.com/cosmobobak/viridithas), [Reckless](https://github.com/codedeliveryservice/Reckless), [akimbo](https://github.com/jw1912/akimbo), [Carp](https://github.com/dede1751/carp), [Ethereal](https://github.com/AndyGrant/Ethereal), [Berserk](https://github.com/jhonnold/berserk), [Obsidian](https://github.com/gab8192/Obsidian), [Stormphrax](https://github.com/Ciekce/Stormphrax), [PlentyChess](https://github.com/Yoshie2000/PlentyChess), [OpenBench](https://github.com/AndyGrant/OpenBench), [Stockfish wiki](https://github.com/official-stockfish/Stockfish/wiki).

Discussions: [Stockfish PR #6173](https://github.com/official-stockfish/Stockfish/pull/6173), [fishtest #2077](https://github.com/official-stockfish/fishtest/issues/2077), [Monty PR #62](https://github.com/official-monty/Monty/pull/62).

Platform: [`std::thread::scope`](https://doc.rust-lang.org/std/thread/fn.scope.html), [`LazyLock`](https://doc.rust-lang.org/std/sync/struct.LazyLock.html), [rustc deny-by-default lints](https://doc.rust-lang.org/rustc/lints/listing/deny-by-default.html), [mmap(2)](https://man7.org/linux/man-pages/man2/mmap.2.html), [AMD Ryzen 9 5900XT](https://www.amd.com/en/products/processors/desktops/ryzen/5000-series/amd-ryzen-9-5900xt.html).

Paper: J.-C. Weill, "The ABDADA Distributed Minimax-Search Algorithm", ICCA Journal 19(1), 1996, [doi:10.3233/ICG-1996-19102](https://doi.org/10.3233/ICG-1996-19102) (abstract only).

Mudskipper: [nnue-inference.md](nnue-inference.md), [nnue-width.md](nnue-width.md), [best-move-stability.md](best-move-stability.md), [search-tuning.md](search-tuning.md), [ADR-0005](../adr/), issues #27, #132, #142, #143, #164.
