//! Why a text or a set of parts is no [`Iso8601Duration`](crate::duration::Iso8601Duration).

use crate::duration::{MAX_DAYS, MAX_MICROSECONDS, MAX_MONTHS};
use thiserror::Error;

/// Why a text or a set of parts is no [`Iso8601Duration`](crate::duration::Iso8601Duration).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Iso8601DurationError {
    /// The text does not follow the ISO 8601 duration grammar.
    #[error("not an ISO 8601 duration at position {position}")]
    Malformed {
        /// Zero-based byte offset of the first character no ISO 8601 duration
        /// continues with, or the text's length when it ends early.
        position: usize,
    },
    /// A number of the text has more than 38 fractional digits, or more
    /// digits than 2^128 - 1 holds.
    #[error("an ISO 8601 duration number has more than 38 fractional digits or exceeds 2^128 - 1")]
    NumberOutOfRange,
    /// The years and months make more months than a duration holds.
    #[error("an ISO 8601 duration holds at most {MAX_MONTHS} months, a year counted as 12")]
    MonthsOutOfRange,
    /// The weeks and days, with the days a fraction of a month carries, make
    /// more days than a duration holds.
    #[error("an ISO 8601 duration holds at most {MAX_DAYS} days, a week counted as 7 and a fraction of a month as 30 days")]
    DaysOutOfRange,
    /// The hours, minutes and seconds, with the time a fraction of a month or
    /// a day carries, make more microseconds than a duration holds.
    #[error("an ISO 8601 duration holds at most {MAX_MICROSECONDS} microseconds of time")]
    TimeOutOfRange,
    /// The months, the days and the microseconds each reach their bound.
    #[error("an ISO 8601 duration may not hold {MAX_MONTHS} months, {MAX_DAYS} days and {MAX_MICROSECONDS} microseconds of time at once")]
    AtEveryBound,
    /// A part is finer than a microsecond once carried down.
    #[error("an ISO 8601 duration is held to the microsecond, and a part of this one is finer")]
    FinerThanMicrosecond,
    /// A part is below zero.
    #[error("an ISO 8601 duration has no part below zero")]
    Negative,
}
