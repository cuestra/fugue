//! Logical time.
//!
//! Logical time orders computation; it is not wall-clock time
//! (LANGUAGE_SPEC.md §6). A [`Tag`] identifies one logical occurrence:
//!
//! * `epoch` — the deployment or explicit restart the occurrence belongs to
//!   (§5/§11). Tags from different epochs are not comparable for consistency
//!   purposes; an epoch change invalidates pending state rather than merging
//!   with it.
//! * `logical_ns` — the logical instant, in nanoseconds. Slice 1 fixes the
//!   resolution at 1 ns and the representation at `i64`
//!   (`~292 years`, ample for a show); see docs/SEMANTICS.md.
//! * `microstep` — the ordering index of independent causes that land on the
//!   same logical instant (§5). Each cause gets its own microstep, so
//!   within-instant ordering is explicit rather than emergent.
//!
//! Ordering is lexicographic over `(epoch, logical_ns, microstep)`.

use std::fmt;

/// Epoch: a deployment revision or an explicit restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Epoch(pub u64);

impl fmt::Display for Epoch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "epoch{}", self.0)
    }
}

/// A logical occurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tag {
    pub epoch: Epoch,
    pub logical_ns: i64,
    pub microstep: u32,
}

impl Tag {
    pub const fn new(epoch: Epoch, logical_ns: i64, microstep: u32) -> Self {
        Self {
            epoch,
            logical_ns,
            microstep,
        }
    }

    /// First tag of an epoch: logical zero, first microstep.
    pub const fn start(epoch: Epoch) -> Self {
        Self::new(epoch, 0, 0)
    }

    pub const fn with_microstep(self, microstep: u32) -> Self {
        Self { microstep, ..self }
    }

    pub const fn logical_now_ns(&self) -> i64 {
        self.logical_ns
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}ns.{}", self.epoch, self.logical_ns, self.microstep)
    }
}

/// An elapsed interval.
///
/// Distinct from `std::time::Duration` on purpose: this one is a logical
/// quantity that may be added to an instant inside one clock domain
/// (LANGUAGE_SPEC.md §4). Slice 1 stores nanoseconds in an `i64` and keeps
/// unit conversion explicit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Duration(i64);

impl Duration {
    pub const ZERO: Duration = Duration(0);

    pub const fn from_nanos(nanos: i64) -> Self {
        Self(nanos)
    }

    pub const fn from_micros(micros: i64) -> Self {
        Self(micros * 1_000)
    }

    pub const fn from_millis(millis: i64) -> Self {
        Self(millis * 1_000_000)
    }

    pub const fn from_secs(secs: i64) -> Self {
        Self(secs * 1_000_000_000)
    }

    pub const fn as_nanos(self) -> i64 {
        self.0
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::Add for Duration {
    type Output = Duration;

    fn add(self, rhs: Duration) -> Duration {
        Duration(self.0 + rhs.0)
    }
}

impl std::ops::Sub for Duration {
    type Output = Duration;

    fn sub(self, rhs: Duration) -> Duration {
        Duration(self.0 - rhs.0)
    }
}

impl fmt::Display for Duration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ns = self.0;
        if ns % 1_000_000_000 == 0 {
            write!(f, "{}s", ns / 1_000_000_000)
        } else if ns % 1_000_000 == 0 {
            write!(f, "{}ms", ns / 1_000_000)
        } else if ns % 1_000 == 0 {
            write!(f, "{}us", ns / 1_000)
        } else {
            write!(f, "{}ns", ns)
        }
    }
}
