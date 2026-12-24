//! Time management: how long a search may take.

use std::time::Duration;

use super::params::{
    CEILING_PERCENT, DEFAULT_MOVES_TO_GO, INCREMENT_PERCENT, OVERRUN_PERCENT, Param,
    STABILITY_CHANGE_PERCENT, STABILITY_FLOOR_PERCENT, STABILITY_STEP_PERCENT,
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

/// Percentages applied to the original soft budget between iterations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StabilityParams {
    change: u32,
    step: u32,
    floor: u32,
}

fn time_param(param: &Param) -> u32 {
    u32::try_from(param.get()).expect("every range in group T starts above zero")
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

/// How long a search may run.
///
/// The search always completes its first iteration, however little time it is given, so
/// that it returns a searched move rather than an arbitrary one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeLimit {
    control: TimeControl,
    /// Original budget before adjusting for best-move stability.
    soft: Duration,
    /// Once this much time has passed, the search stops, even in the middle of an
    /// iteration.
    pub(super) hard: Duration,
}

impl TimeLimit {
    /// The first completed iteration has no preceding move to compare against.
    pub(super) fn soft_after(self, stability: Option<u32>) -> Duration {
        self.soft_after_with(
            stability,
            StabilityParams {
                change: time_param(&STABILITY_CHANGE_PERCENT),
                step: time_param(&STABILITY_STEP_PERCENT),
                floor: time_param(&STABILITY_FLOOR_PERCENT),
            },
        )
    }

    fn soft_after_with(self, stability: Option<u32>, params: StabilityParams) -> Duration {
        let (TimeControl::Clock, Some(count)) = (self.control, stability) else {
            return self.soft;
        };
        let percent = params
            .change
            .saturating_sub(count.saturating_mul(params.step))
            .max(params.floor);
        percent_of(self.soft, percent).min(self.hard)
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
    fn only_a_clock_can_shrink_at_the_ceiling() {
        let clock = Clock {
            time: secs(4),
            moves_to_go: Some(1),
            ..Clock::default()
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, HAND_PICKED);
        assert_eq!(limit.soft_after_with(Some(0), FIXED_STABILITY), secs(3));
        assert_eq!(
            limit.soft_after_with(Some(4), FIXED_STABILITY),
            millis(2400)
        );
        assert_eq!(limit.hard, secs(3));
        let fixed = TimeLimit::movetime(secs(3), NO_OVERHEAD);
        assert_eq!(fixed.soft_after_with(Some(4), FIXED_STABILITY), secs(3));
        let zero = TimeLimit::clock_with(Clock::default(), NO_OVERHEAD, HAND_PICKED);
        assert_eq!(
            zero.soft_after_with(Some(0), FIXED_STABILITY),
            Duration::ZERO
        );
        let tight = TimeParams {
            overrun_percent: 110,
            ..HAND_PICKED
        };
        let clock = Clock {
            time: secs(30),
            ..Clock::default()
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, tight);
        assert_eq!(
            limit.soft_after_with(Some(0), FIXED_STABILITY),
            millis(1100)
        );
    }

    #[test]
    fn stability_scales_the_original_clock_budget() {
        let clock = Clock {
            time: secs(30),
            ..Clock::default()
        };
        let limit = TimeLimit::clock_with(clock, NO_OVERHEAD, HAND_PICKED);
        assert_eq!(limit.soft_after_with(None, FIXED_STABILITY), secs(1));
        for (count, ms) in [
            (1, 1100),
            (2, 1000),
            (3, 900),
            (4, 800),
            (15, 800),
            (0, 1200),
        ] {
            assert_eq!(
                limit.soft_after_with(Some(count), FIXED_STABILITY),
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

    const FIXED_STABILITY: StabilityParams = StabilityParams {
        change: 120,
        step: 10,
        floor: 80,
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
    /// limits tuned in #144, and in the **Tune build**, whatever they are set to. One test,
    /// so that no other test reads the parameters while they are changed.
    #[test]
    fn clock_reads_the_time_parameters() {
        let clock = Clock {
            time: secs(62),
            increment: secs(1),
            moves_to_go: None,
        };
        let limit = TimeLimit::clock(clock, NO_OVERHEAD);
        assert_eq!(limit.soft, millis(2_860));
        assert_eq!(limit.hard, Duration::from_micros(9_952_800));
        assert_eq!(limit.soft_after(Some(0)), Duration::from_micros(3_460_600));
        assert_eq!(limit.soft_after(Some(5)), Duration::from_micros(2_230_800));

        #[cfg(feature = "tune")]
        {
            let clock = Clock {
                time: secs(66),
                ..clock
            };
            let params = [
                (&DEFAULT_MOVES_TO_GO, OTHER_PARAMS.default_moves_to_go),
                (&INCREMENT_PERCENT, OTHER_PARAMS.increment_percent),
                (&OVERRUN_PERCENT, OTHER_PARAMS.overrun_percent),
                (&CEILING_PERCENT, OTHER_PARAMS.ceiling_percent),
                (&STABILITY_CHANGE_PERCENT, 130),
                (&STABILITY_STEP_PERCENT, 15),
                (&STABILITY_FLOOR_PERCENT, 70),
            ];
            for (param, value) in params {
                param.set(i32::try_from(value).expect("test values fit in i32"));
            }
            let tuned = TimeLimit::clock(clock, NO_OVERHEAD);
            let scaled = [0, 1, 5].map(|count| tuned.soft_after(Some(count)));
            let fixed = TimeLimit::clock_with(clock, NO_OVERHEAD, HAND_PICKED)
                .soft_after_with(Some(1), FIXED_STABILITY);
            for (param, _) in params {
                param.set(param.default);
            }
            assert_eq!((tuned.soft, tuned.hard), (millis(3_800), millis(9_500)));
            assert_eq!(scaled, [millis(4940), millis(4370), millis(2660)]);
            assert_eq!(fixed, millis(3245));
        }
    }
}
