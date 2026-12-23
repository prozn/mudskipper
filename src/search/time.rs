//! Time management: how long a search may take.

use std::time::Duration;

use super::params::{
    CEILING_PERCENT, DEFAULT_MOVES_TO_GO, INCREMENT_PERCENT, OVERRUN_PERCENT, Param,
    SCORE_DROP_DEAD_ZONE_CP, SCORE_DROP_FULL_CP, SCORE_DROP_MAX_BONUS_PERCENT,
    SCORE_DROP_MIN_DEPTH, STABILITY_CHANGE_PERCENT, STABILITY_FLOOR_PERCENT,
    STABILITY_STEP_PERCENT,
};

/// The **Search parameters** that share out the clock (group T), as whole numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TimeParams {
    /// Moves assumed left in the game when the time control does not say.
    default_moves_to_go: u32,
    /// The share of the increment added to each move's planned time, in per cent.
    increment_percent: u32,
    /// How long a search may run to finish an iteration, in per cent of the planned time.
    overrun_percent: u32,
    /// The share of the time left that one move may never exceed, in per cent.
    ceiling_percent: u32,
}

/// Adjustments applied to the original soft budget between iterations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScalingParams {
    change: u32,
    step: u32,
    floor: u32,
    min_depth: u32,
    dead_zone_cp: u32,
    full_drop_cp: u32,
    max_bonus: u32,
}

fn time_param(param: &Param) -> u32 {
    u32::try_from(param.get()).expect("group T parameters are nonnegative")
}

impl TimeParams {
    /// Returns the parameters' current values.
    fn current() -> Self {
        Self {
            default_moves_to_go: time_param(&DEFAULT_MOVES_TO_GO),
            increment_percent: time_param(&INCREMENT_PERCENT),
            overrun_percent: time_param(&OVERRUN_PERCENT),
            ceiling_percent: time_param(&CEILING_PERCENT),
        }
    }
}

/// Returns `percent` per cent of `time`, saturating rather than overflowing.
fn percent_of(time: Duration, percent: u32) -> Duration {
    time.saturating_mul(percent) / 100
}

/// The side to move's clock in a game played with a time control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    /// The time left.
    pub time: Duration,
    /// The time added after each move.
    pub increment: Duration,
    /// The moves left until the next time control, if the time control has one.
    pub moves_to_go: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeControl {
    Clock,
    Movetime,
}

/// Completed root iteration used to decide whether to start another depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IterationTiming {
    /// Completed depth in plies.
    pub(super) depth: u32,
    /// Consecutive agreements on the best move.
    pub(super) stability: u32,
    /// Decrease from the preceding score in centipawns, zero for mate scores.
    pub(super) drop_cp: u32,
}

/// How long a search may run.
///
/// The search always completes its first iteration, however little time it is given, so
/// that it returns a searched move rather than an arbitrary one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeLimit {
    control: TimeControl,
    /// Original budget before adjusting for stability and score drop.
    soft: Duration,
    /// Once this much time has passed, the search stops, even in the middle of an
    /// iteration.
    pub(super) hard: Duration,
}

impl TimeLimit {
    /// Scales the original clock budget by best-move stability, then applies the
    /// latest score-drop bonus before capping at the hard limit. The first iteration
    /// has no previous move or score to compare. Explicit movetime stays fixed.
    pub(super) fn soft_after(self, last: IterationTiming) -> Duration {
        self.soft_after_with(
            last,
            ScalingParams {
                change: time_param(&STABILITY_CHANGE_PERCENT),
                step: time_param(&STABILITY_STEP_PERCENT),
                floor: time_param(&STABILITY_FLOOR_PERCENT),
                min_depth: time_param(&SCORE_DROP_MIN_DEPTH),
                dead_zone_cp: time_param(&SCORE_DROP_DEAD_ZONE_CP),
                full_drop_cp: time_param(&SCORE_DROP_FULL_CP),
                max_bonus: time_param(&SCORE_DROP_MAX_BONUS_PERCENT),
            },
        )
    }

    fn soft_after_with(self, last: IterationTiming, params: ScalingParams) -> Duration {
        if self.control == TimeControl::Movetime || last.depth < 2 {
            return self.soft;
        }
        let percent = params
            .change
            .saturating_sub(last.stability.saturating_mul(params.step))
            .max(params.floor);
        let bonus = if last.depth >= params.min_depth {
            // The tuning ranges keep full_drop_cp strictly above dead_zone_cp.
            let span = params.full_drop_cp - params.dead_zone_cp;
            let excess = last.drop_cp.saturating_sub(params.dead_zone_cp).min(span);
            params.max_bonus * excess / span
        } else {
            0
        };
        percent_of(percent_of(self.soft, percent), 100 + bonus).min(self.hard)
    }

    /// Returns the limit for a search given `movetime` to move, keeping `overhead` back
    /// for communication delays.
    #[must_use]
    pub fn movetime(movetime: Duration, overhead: Duration) -> Self {
        let time = movetime.saturating_sub(overhead);
        Self {
            control: TimeControl::Movetime,
            soft: time,
            hard: time,
        }
    }

    /// Returns the limit for a search with `clock` showing the time left, keeping
    /// `overhead` back for communication delays.
    ///
    /// The search aims to spend an equal share of the time left on each move until the
    /// next time control, plus most of the increment. It may run several times that to
    /// finish an iteration, but never past a fixed share of the time left. The shares are
    /// **Search parameters** (group T).
    #[must_use]
    pub fn clock(clock: Clock, overhead: Duration) -> Self {
        Self::clock_with(clock, overhead, TimeParams::current())
    }

    /// Returns the limit for [`clock`](Self::clock) with the time management parameters
    /// `params`.
    fn clock_with(clock: Clock, overhead: Duration, params: TimeParams) -> Self {
        let available = clock.time.saturating_sub(overhead);
        let ceiling = percent_of(available, params.ceiling_percent);
        let moves = clock
            .moves_to_go
            .unwrap_or(params.default_moves_to_go)
            .max(1);
        let planned = available / moves + percent_of(clock.increment, params.increment_percent);
        let soft = planned.min(ceiling);
        Self {
            control: TimeControl::Clock,
            soft,
            hard: percent_of(soft, params.overrun_percent).min(ceiling),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_OVERHEAD: Duration = Duration::ZERO;

    #[test]
    fn score_drop_extends_only_the_next_clock_budget() {
        let clock = Clock {
            time: secs(30),
            ..Clock::default()
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, HAND_PICKED);
        let early = IterationTiming {
            depth: 3,
            stability: 2,
            drop_cp: 100,
        };
        assert_eq!(limit.soft_after_with(early, FIXED_SCALING), secs(1));
        for (drop_cp, ms) in [
            (0, 1000),
            (15, 1000),
            (18, 1000),
            (32, 1050),
            (66, 1150),
            (100, 1250),
            (150, 1250),
            (0, 1000),
        ] {
            assert_eq!(
                limit.soft_after_with(
                    IterationTiming {
                        depth: 4,
                        drop_cp,
                        ..early
                    },
                    FIXED_SCALING
                ),
                millis(ms),
                "drop {drop_cp}"
            );
        }
        let settled = IterationTiming {
            depth: 5,
            stability: 4,
            drop_cp: 100,
        };
        assert_eq!(limit.soft_after_with(settled, FIXED_SCALING), secs(1));
        assert_eq!(
            limit.soft_after_with(
                IterationTiming {
                    stability: 0,
                    ..settled
                },
                FIXED_SCALING
            ),
            millis(1500)
        );
    }

    #[test]
    fn only_a_clock_can_shrink_at_the_ceiling() {
        let clock = Clock {
            time: secs(4),
            moves_to_go: Some(1),
            ..Clock::default()
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, HAND_PICKED);
        let changed = IterationTiming {
            depth: 16,
            stability: 0,
            drop_cp: 100,
        };
        let stable = IterationTiming {
            depth: 16,
            stability: 4,
            drop_cp: 0,
        };
        assert_eq!(limit.soft_after_with(changed, FIXED_SCALING), secs(3));
        assert_eq!(limit.soft_after_with(stable, FIXED_SCALING), millis(2400));
        assert_eq!(limit.hard, secs(3));
        let fixed = TimeLimit::movetime(secs(3), NO_OVERHEAD);
        assert_eq!(
            fixed.soft_after_with(
                IterationTiming {
                    drop_cp: 32,
                    ..stable
                },
                FIXED_SCALING
            ),
            secs(3)
        );
        let zero = TimeLimit::clock_with(Clock::default(), NO_OVERHEAD, HAND_PICKED);
        assert_eq!(zero.soft_after_with(changed, FIXED_SCALING), Duration::ZERO);
        let tight = TimeParams {
            overrun_percent: 110,
            ..HAND_PICKED
        };
        let clock = Clock {
            time: secs(30),
            ..Clock::default()
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, tight);
        assert_eq!(limit.soft_after_with(changed, FIXED_SCALING), millis(1100));
    }

    #[test]
    fn stability_scales_the_original_clock_budget() {
        let clock = Clock {
            time: secs(30),
            ..Clock::default()
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, HAND_PICKED);
        let first = IterationTiming {
            depth: 1,
            stability: 0,
            drop_cp: 0,
        };
        assert_eq!(limit.soft_after_with(first, FIXED_SCALING), secs(1));
        for (count, ms) in [
            (1, 1100),
            (2, 1000),
            (3, 900),
            (4, 800),
            (15, 800),
            (0, 1200),
        ] {
            assert_eq!(
                limit.soft_after_with(
                    IterationTiming {
                        depth: 16,
                        stability: count,
                        ..first
                    },
                    FIXED_SCALING
                ),
                millis(ms),
                "count {count}"
            );
        }
    }

    /// Hand-picked clock values from before #99 and stability values from #141.
    /// Keep these fixed so tuning group T cannot change the worked examples.
    const HAND_PICKED: TimeParams = TimeParams {
        default_moves_to_go: 30,
        increment_percent: 75,
        overrun_percent: 300,
        ceiling_percent: 75,
    };

    const FIXED_SCALING: ScalingParams = ScalingParams {
        change: 120,
        step: 10,
        floor: 80,
        min_depth: 4,
        dead_zone_cp: 15,
        full_drop_cp: 100,
        max_bonus: 25,
    };

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn millis(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn sudden_death_spreads_the_time_over_thirty_moves_and_may_overrun_threefold() {
        let clock = Clock {
            time: secs(60),
            ..Clock::default()
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, HAND_PICKED);
        assert_eq!(limit.soft, secs(2));
        assert_eq!(limit.hard, secs(6));
    }

    #[test]
    fn three_quarters_of_the_increment_is_added_to_the_planned_time() {
        let clock = Clock {
            time: secs(60),
            increment: secs(1),
            moves_to_go: None,
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, HAND_PICKED);
        assert_eq!(limit.soft, millis(2_750));
        assert_eq!(limit.hard, millis(8_250));
    }

    #[test]
    fn no_move_may_take_more_than_three_quarters_of_the_time_left() {
        let clock = Clock {
            time: secs(4),
            increment: secs(10),
            moves_to_go: Some(1),
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, HAND_PICKED);
        assert_eq!(limit.soft, secs(3));
        assert_eq!(limit.hard, secs(3));
    }

    #[test]
    fn overhead_is_kept_back_before_the_time_is_shared_out() {
        let clock = Clock {
            time: secs(10),
            increment: Duration::ZERO,
            moves_to_go: Some(10),
        };
        let limit = TimeLimit::clock_with(clock, secs(5), HAND_PICKED);
        assert_eq!(limit.soft, millis(500));
        assert_eq!(limit.hard, millis(1_500));
    }

    /// Twenty moves, half the increment, an overrun of 2.5 times and a ceiling of 60 per
    /// cent: values unlike the defaults, so that each one shows in the limits.
    const OTHER_PARAMS: TimeParams = TimeParams {
        default_moves_to_go: 20,
        increment_percent: 50,
        overrun_percent: 250,
        ceiling_percent: 60,
    };

    #[test]
    fn each_time_parameter_shapes_the_limits() {
        let clock = Clock {
            time: secs(60),
            increment: secs(1),
            moves_to_go: None,
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, OTHER_PARAMS);
        assert_eq!(limit.soft, millis(3_500));
        assert_eq!(limit.hard, millis(8_750));
    }

    #[test]
    fn the_ceiling_parameter_caps_both_limits() {
        let clock = Clock {
            time: secs(10),
            increment: secs(10),
            moves_to_go: Some(1),
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, OTHER_PARAMS);
        assert_eq!(limit.soft, secs(6));
        assert_eq!(limit.hard, secs(6));
    }

    /// Reads the clock through the live **Search parameters**: at their defaults, the
    /// limits tuned in #99, and in the **Tune build**, whatever they are set to. One test,
    /// so that no other test reads the parameters while they are changed.
    #[test]
    fn clock_reads_the_time_parameters() {
        let clock = Clock {
            time: secs(66),
            increment: secs(1),
            moves_to_go: None,
        };
        let limit = TimeLimit::clock(clock, NO_OVERHEAD);
        assert_eq!((limit.soft, limit.hard), (millis(2_760), millis(9_246)));

        #[cfg(feature = "tune")]
        {
            let params = [
                (&DEFAULT_MOVES_TO_GO, OTHER_PARAMS.default_moves_to_go),
                (&INCREMENT_PERCENT, OTHER_PARAMS.increment_percent),
                (&OVERRUN_PERCENT, OTHER_PARAMS.overrun_percent),
                (&CEILING_PERCENT, OTHER_PARAMS.ceiling_percent),
                (&STABILITY_CHANGE_PERCENT, 130),
                (&STABILITY_STEP_PERCENT, 15),
                (&STABILITY_FLOOR_PERCENT, 70),
                (&SCORE_DROP_MIN_DEPTH, 8),
                (&SCORE_DROP_DEAD_ZONE_CP, 40),
                (&SCORE_DROP_FULL_CP, 50),
                (&SCORE_DROP_MAX_BONUS_PERCENT, 50),
            ];
            for (param, value) in params {
                param.set(i32::try_from(value).expect("test values fit in i32"));
            }
            let tuned = TimeLimit::clock(clock, NO_OVERHEAD);
            let scaled = [0, 1, 5].map(|stability| {
                tuned.soft_after(IterationTiming {
                    depth: 6,
                    stability,
                    drop_cp: 0,
                })
            });
            let drops = [7, 8].map(|depth| {
                tuned.soft_after(IterationTiming {
                    depth,
                    stability: 5,
                    drop_cp: 45,
                })
            });
            let fixed = TimeLimit::clock_with(clock, NO_OVERHEAD, HAND_PICKED);
            let agreement = IterationTiming {
                depth: 16,
                stability: 1,
                drop_cp: 0,
            };

            let fixed_budget = fixed.soft_after_with(agreement, FIXED_SCALING);

            // Exercise the earliest start and widest ramp through the live Tune options.
            SCORE_DROP_MIN_DEPTH.set(2);
            SCORE_DROP_DEAD_ZONE_CP.set(0);
            SCORE_DROP_FULL_CP.set(200);
            SCORE_DROP_MAX_BONUS_PERCENT.set(5);
            let one_second = TimeLimit::clock_with(
                Clock {
                    time: secs(30),
                    ..Clock::default()
                },
                NO_OVERHEAD,
                HAND_PICKED,
            );
            let wide = [0, 40, 199, 200].map(|drop_cp| {
                one_second.soft_after(IterationTiming {
                    depth: 2,
                    stability: 0,
                    drop_cp,
                })
            });
            for (param, _) in params {
                param.set(param.default);
            }
            assert_eq!((tuned.soft, tuned.hard), (millis(3_800), millis(9_500)));
            assert_eq!(scaled, [millis(4940), millis(4370), millis(2660)]);
            assert_eq!(fixed_budget, millis(3245));
            // A move change gives 130% before the 0%, 1%, 4% and 5% bonuses.
            assert_eq!(
                wide,
                [millis(1300), millis(1313), millis(1352), millis(1365)]
            );
            assert_eq!(drops, [millis(2660), millis(3325)]);
        }
    }
}
