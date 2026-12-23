//! The instantaneous-cause schedule.
//!
//! Slice 1's scheduler is small enough to state plainly: a set of periodic
//! control clocks, and a rule that every cause landing on one logical instant
//! gets its own microstep in the order §5 prescribes.
//!
//! There is no wall clock here at all. Real clocks (PTP, media sample clocks)
//! arrive with milestone 5, and they will *map* onto this structure rather
//! than replace it: a clock tick is a cause, and a media position is a
//! different clock domain, not a different executor.

use crate::ir::{ClockId, Duration};

/// Tick times of one periodic clock, as an arithmetic progression in logical
/// nanoseconds. Kept separate from the executor so the tick arithmetic can be
/// tested on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scheduler {
    clock: ClockId,
    period_ns: i64,
}

impl Scheduler {
    /// `None` when the clock is not periodic: a clock without a period never
    /// triggers an operator, which validation reports as `E_CLOCK_NOT_PERIODIC`
    /// rather than silently running nothing.
    pub fn new(clock: ClockId, period: Duration) -> Option<Self> {
        if period.as_nanos() <= 0 {
            return None;
        }
        Some(Self {
            clock,
            period_ns: period.as_nanos(),
        })
    }

    pub fn clock(&self) -> &ClockId {
        &self.clock
    }

    pub fn period_ns(&self) -> i64 {
        self.period_ns
    }

    /// Tick instants strictly after `after_ns` and at or before `until_ns`.
    pub fn ticks_in(&self, after_ns: i64, until_ns: i64) -> impl Iterator<Item = i64> + '_ {
        let period = self.period_ns;
        let first = after_ns.div_euclid(period) + 1;
        let last = until_ns.div_euclid(period);
        (first..=last).map(move |k| k * period)
    }
}
