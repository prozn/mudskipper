//! The **Tune build**'s **Search parameters** as UCI options (Seam 1).

#![cfg(feature = "tune")]

#[expect(dead_code, reason = "these tests use only part of the shared harness")]
mod common;

use common::Engine;

/// Group A, as #94 lists it, with the defaults tuned in #84 and re-tuned in #107 and #160
/// (`SEE_PRUNING_HISTORY_DIVISOR` re-tuned with group C instead): name, default, min and
/// max.
const GROUP_A: [(&str, i32, i32, i32); 6] = [
    ("RFP_MARGIN", 37, 20, 160),
    ("FP_BASE_MARGIN", 91, 20, 250),
    ("FP_DEPTH_MARGIN", 57, 20, 160),
    ("SEE_PRUNING_DEPTH_MARGIN", 70, 30, 180),
    ("SEE_PRUNING_HISTORY_DIVISOR", 88, 16, 256),
    ("ASPIRATION_DELTA", 15, 5, 50),
];

/// Group B, as #94 lists it, with the defaults tuned in #97 (`HISTORY_DIVISOR` re-tuned
/// with group C): name, default, min and max.
/// The reduction tables' bases and divisors are ×100. The history bonus parameters left
/// the group when #98 split them into [`HISTORY_BONUS_AND_MALUS`].
const GROUP_B: [(&str, i32, i32, i32); 7] = [
    ("HISTORY_DIVISOR", 7944, 2048, 16384),
    ("QUIET_LMR_BASE", 79, 25, 150),
    ("QUIET_LMR_DIVISOR", 198, 150, 350),
    ("NOISY_LMR_BASE", 14, -50, 100),
    ("NOISY_LMR_DIVISOR", 363, 200, 550),
    ("VICTIM_WEIGHT", 16, 4, 48),
    ("PROMOTION_DIVISOR", 11, 4, 30),
];

/// The history bonus and malus, split by #98 for quiet and noisy history, with the
/// defaults tuned with group C: name, default, min and max.
const HISTORY_BONUS_AND_MALUS: [(&str, i32, i32, i32); 12] = [
    ("QUIET_BONUS_PER_PLY", 298, 100, 600),
    ("QUIET_BONUS_OFFSET", 263, 0, 600),
    ("QUIET_MAX_BONUS", 1536, 500, 3000),
    ("QUIET_MALUS_PER_PLY", 296, 100, 600),
    ("QUIET_MALUS_OFFSET", 278, 0, 600),
    ("QUIET_MAX_MALUS", 1395, 500, 3000),
    ("NOISY_BONUS_PER_PLY", 275, 100, 600),
    ("NOISY_BONUS_OFFSET", 241, 0, 600),
    ("NOISY_MAX_BONUS", 1405, 500, 3000),
    ("NOISY_MALUS_PER_PLY", 313, 100, 600),
    ("NOISY_MALUS_OFFSET", 246, 0, 600),
    ("NOISY_MAX_MALUS", 1484, 500, 3000),
];

/// The null-move reduction and late move pruning count, rewritten by #92 in finer units
/// (the reduction ×256, the count ×100), with the defaults tuned with group C: name,
/// default, min and max.
const NMP_AND_LMP: [(&str, i32, i32, i32); 4] = [
    ("NMP_BASE_REDUCTION", 756, 384, 1536),
    ("NMP_DEPTH_REDUCTION", 91, 43, 172),
    ("LMP_BASE_MOVES", 330, 150, 600),
    ("LMP_DEPTH_MOVES", 61, 25, 150),
];

/// Group D integer thresholds (#108), with their defaults and bounds.
const GROUP_D: [(&str, i32, i32, i32); 8] = [
    ("RFP_MAX_DEPTH", 7, 3, 12),
    ("FP_MAX_DEPTH", 7, 2, 10),
    ("LMP_MAX_DEPTH", 8, 3, 13),
    ("NMP_MIN_DEPTH", 2, 2, 7),
    ("LMR_MIN_DEPTH", 3, 3, 7),
    ("IIR_MIN_DEPTH", 4, 2, 8),
    ("ASPIRATION_MIN_DEPTH", 4, 2, 8),
    ("LMR_FULL_DEPTH_MOVES", 4, 1, 8),
];

/// Group T parameters do not affect a fixed-depth search without a clock.
const TIME_MANAGEMENT: [(&str, i32, i32, i32); 7] = [
    ("DEFAULT_MOVES_TO_GO", 31, 10, 60),
    ("INCREMENT_PERCENT", 86, 25, 125),
    ("OVERRUN_PERCENT", 348, 100, 600),
    ("CEILING_PERCENT", 74, 30, 90),
    ("STABILITY_CHANGE_PERCENT", 121, 105, 150),
    ("STABILITY_STEP_PERCENT", 10, 5, 20),
    ("STABILITY_FLOOR_PERCENT", 78, 60, 95),
];

/// The **Search parameters** that shape the search itself: group A, group B, the history
/// bonus and malus, null-move reduction, late move pruning count and integer thresholds.
fn tree_params() -> impl Iterator<Item = (&'static str, i32, i32, i32)> {
    GROUP_A
        .into_iter()
        .chain(GROUP_B)
        .chain(HISTORY_BONUS_AND_MALUS)
        .chain(NMP_AND_LMP)
        .chain(GROUP_D)
}

/// Every **Search parameter**: those that shape the search, then time management.
fn all_params() -> impl Iterator<Item = (&'static str, i32, i32, i32)> {
    tree_params().chain(TIME_MANAGEMENT)
}

#[test]
fn uci_lists_each_search_parameter_as_a_spin_option() {
    let mut engine = Engine::start();
    engine.send("uci");
    let lines = engine.expect_line("uciok");
    for (name, default, min, max) in all_params() {
        let expected =
            format!("option name {name} type spin default {default} min {min} max {max}");
        assert!(
            lines.contains(&expected),
            "uci should list {expected:?}: {lines:?}"
        );
    }
}

/// A middlegame where every **Search parameter** that shapes the search, but
/// `PROMOTION_DIVISOR`, matters within a shallow search.
const POSITION: &str =
    "position fen r1bq1rk1/pp2bppp/2n1pn2/3p4/2PP4/2N2N2/PP2BPPP/R2QKB1R w KQ - 0 8";

/// A pawn race where both sides can promote within a shallow search, so that
/// `PROMOTION_DIVISOR` matters.
const PROMOTION_POSITION: &str = "position fen 8/1P2k3/8/8/8/8/2p1K3/8 w - - 0 1";

/// The position in which setting the **Search parameter** `name` changes a shallow search.
fn position_for(name: &str) -> &'static str {
    if name == "PROMOTION_DIVISOR" {
        PROMOTION_POSITION
    } else {
        POSITION
    }
}

/// Searches [`POSITION`] to `depth` from a cleared search state, and returns the node
/// count the last `info` line reports.
fn nodes_at_depth(engine: &mut Engine, depth: u32) -> u64 {
    nodes_at_depth_in(engine, POSITION, depth)
}

/// Searches `position`, a `position` command, to `depth` from a cleared search state, and
/// returns the node count the last `info` line reports.
fn nodes_at_depth_in(engine: &mut Engine, position: &str, depth: u32) -> u64 {
    engine.send("ucinewgame");
    engine.send(position);
    engine.send(&format!("go depth {depth}"));
    let reply = engine.read_line_matching("a bestmove line", |line| line.starts_with("bestmove "));
    let last = reply
        .before
        .iter()
        .rev()
        .find(|line| line.starts_with("info depth"))
        .unwrap_or_else(|| panic!("no info depth line before bestmove: {:?}", reply.before));
    let mut words = last.split_whitespace();
    words.find(|&word| word == "nodes");
    words
        .next()
        .and_then(|nodes| nodes.parse().ok())
        .unwrap_or_else(|| panic!("info line has no node count: {last:?}"))
}

#[test]
fn setting_a_search_parameter_changes_the_search_until_it_is_restored() {
    // Since reverse futility pruning gained its improving term (#107), NMP_DEPTH_REDUCTION
    // at its minimum no longer changes the node count in POSITION at depth 8.
    let mut engine = Engine::start();
    for (name, default, min, max) in tree_params() {
        // NMP and LMR already start at their minimum depths. Earlier aspiration windows leave
        // the node count unchanged in POSITION at depth 9.
        let value = if default == min || name == "ASPIRATION_MIN_DEPTH" {
            max
        } else {
            min
        };
        // With gen4-512-mixed, the noisy malus settings need one more ply
        // to affect the node count in this position.
        let depth = match name {
            "NOISY_MALUS_OFFSET" | "NOISY_MAX_MALUS" => 10,
            _ => 9,
        };
        let position = position_for(name);
        let baseline = nodes_at_depth_in(&mut engine, position, depth);
        engine.send(&format!("setoption name {name} value {value}"));
        let changed = nodes_at_depth_in(&mut engine, position, depth);
        assert_ne!(
            changed, baseline,
            "setting {name} to {value} should change the node count at depth {depth}"
        );
        engine.send(&format!("setoption name {name} value {default}"));
        let restored = nodes_at_depth_in(&mut engine, position, depth);
        assert_eq!(
            restored, baseline,
            "restoring {name} to {default} should restore the node count at depth {depth}"
        );
    }
}

#[test]
fn setting_a_reduction_parameter_rebuilds_the_tables_until_it_is_restored() {
    const DEPTH: u32 = 8;
    // NOISY_LMR_BASE at its minimum checks that a negative base is accepted.
    const REDUCTION_PARAMS: [(&str, i32, i32); 4] = [
        ("QUIET_LMR_BASE", 79, 150),
        ("QUIET_LMR_DIVISOR", 198, 150),
        ("NOISY_LMR_BASE", 14, -50),
        ("NOISY_LMR_DIVISOR", 363, 200),
    ];
    let fresh = nodes_at_depth(&mut Engine::start(), DEPTH);
    let mut engine = Engine::start();
    for (name, default, value) in REDUCTION_PARAMS {
        engine.send(&format!("setoption name {name} value {value}"));
        let changed = nodes_at_depth(&mut engine, DEPTH);
        assert_ne!(
            changed, fresh,
            "setting {name} to {value} should change the node count at depth {DEPTH}"
        );
        engine.send(&format!("setoption name {name} value {default}"));
        let restored = nodes_at_depth(&mut engine, DEPTH);
        assert_eq!(
            restored, fresh,
            "restoring {name} to {default} should give a fresh engine's node count at depth {DEPTH}"
        );
    }
}

#[test]
fn out_of_range_search_parameter_is_refused_and_engine_keeps_running() {
    const DEPTH: u32 = 6;
    let mut engine = Engine::start();
    let baseline = nodes_at_depth(&mut engine, DEPTH);
    for (name, _, min, max) in all_params() {
        for value in [min - 1, max + 1] {
            engine.send(&format!("setoption name {name} value {value}"));
            let reply = engine.expect_info_string();
            assert!(
                reply.contains(&format!("from {min} to {max}")),
                "refusing {name} = {value} should give the range: {reply:?}"
            );
        }
    }
    assert!(
        engine.is_running(),
        "engine exited after a refused setoption"
    );
    assert_eq!(
        nodes_at_depth(&mut engine, DEPTH),
        baseline,
        "a refused setoption should leave every parameter at its default"
    );
}
