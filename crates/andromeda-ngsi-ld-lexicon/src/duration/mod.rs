//! The ISO 8601 duration every NGSI-LD duration member carries.
//!
//! ETSI GS CIM 009 v1.9.1 types `refreshRate` (Table 5.2.9-1), `cacheDuration`
//! (Table 5.2.34-1), `contextSourceUptime` (Table 5.2.40-1), `snapshotLifetime`
//! (Table 5.2.41-1), `entityMapLifetime` and `aggrPeriodDuration` (clause
//! 4.5.19) as a string representing a duration in ISO 8601 format, with no
//! lower bound, so `PT0S` is as valid as `PT1H`. Clause 4.5.19.1 gives the
//! format with designators, which ISO 8601-1:2019 clause 5.5.2 defines: no sign,
//! a comma or a full stop as the decimal sign, and a fraction only on the lowest
//! component written.
//!
//! A duration is held as whole months, whole days and whole microseconds, the
//! three parts the temporal store holds a period in, so a lifetime, a cache
//! duration and an aggregation period mean one length. A year is 12 months, a
//! week 7 days, a fraction of a month 30 days (ISO 8601-1:2019 clause 3.1.2.18
//! note 2) and a fraction of a day 24 hours, each carried exactly. A month
//! keeps its calendar meaning, so only a duration without months has a fixed
//! length. A duration is written back from its parts: months as years and
//! months, days as days, the time as hours, minutes and seconds, and zero as
//! `PT0S`, so `PT90M` reads back `PT1H30M` and `P2W` reads back `P14D`.

mod carry;
pub mod error;
#[cfg(test)]
mod tests;

use crate::duration::{carry::carried, error::Iso8601DurationError};
use chrono::{DateTime, NaiveDate, Utc};
use serde_with::{DeserializeFromStr, SerializeDisplay};
use std::{fmt, str::FromStr, time::Duration};
use tempora::{Decimal, DecimalOutOfRange, iso};

/// The most months a duration holds, the bound of a signed 32-bit count.
const MAX_MONTHS: u32 = i32::MAX.unsigned_abs();

/// The most days a duration holds, the bound of a signed 32-bit count.
const MAX_DAYS: u32 = i32::MAX.unsigned_abs();

/// The most microseconds of time a duration holds, the bound of a signed
/// 64-bit count.
const MAX_MICROSECONDS: u64 = i64::MAX.unsigned_abs();

/// The months of a year.
const MONTHS_PER_YEAR: u32 = 12;

/// The seconds of a day of 24 hours.
const SECONDS_PER_DAY: u32 = 86_400;

/// The microseconds of a second.
const MICROSECONDS_PER_SECOND: u64 = 1_000_000;

/// The microseconds of a minute.
const MICROSECONDS_PER_MINUTE: u64 = 60 * MICROSECONDS_PER_SECOND;

/// The microseconds of an hour.
const MICROSECONDS_PER_HOUR: u64 = 60 * MICROSECONDS_PER_MINUTE;

/// The microseconds of a day of 24 hours.
const MICROSECONDS_PER_DAY: u64 = 24 * MICROSECONDS_PER_HOUR;

/// The fractional digits of a second written to the microsecond.
const MICROSECOND_DIGITS: u8 = 6;

/// The whole days between the first and the last day `chrono` holds, more
/// than any two instants lie apart.
const CHRONO_SPAN_DAYS: i64 = NaiveDate::MAX.signed_duration_since(NaiveDate::MIN).num_days();

const _: () = assert!(CHRONO_SPAN_DAYS < MAX_DAYS as i64, "two instants lie fewer days apart than a duration holds");

/// An ISO 8601 duration, held as whole months, whole days and whole
/// microseconds.
///
/// Each part is at most its bound (2,147,483,647 months, 2,147,483,647 days
/// and 9,223,372,036,854,775,807 microseconds), and not all three are at
/// their bounds at once. Two durations are equal when their parts are: `PT90M`
/// equals `PT1H30M`, and `P1D` differs from `PT24H`, since a day keeps its
/// calendar meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SerializeDisplay, DeserializeFromStr)]
pub struct Iso8601Duration {
    /// Whole months, a year counted as 12.
    months: u32,
    /// Whole days, a week counted as 7 and a fraction of a month as 30 days.
    days: u32,
    /// Whole microseconds of hours, minutes and seconds, with the time a
    /// fraction of a month or a day carries.
    microseconds: u64,
}

impl Iso8601Duration {
    /// The duration of no length, written `PT0S`.
    pub const ZERO: Iso8601Duration = Iso8601Duration {
        months: 0,
        days: 0,
        microseconds: 0,
    };

    /// A duration of `months`, `days` and `microseconds`.
    ///
    /// # Errors
    ///
    /// The bound a part exceeds, or [`Iso8601DurationError::AtEveryBound`]
    /// when every part reaches its bound.
    const fn new(months: u32, days: u32, microseconds: u64) -> Result<Iso8601Duration, Iso8601DurationError> {
        if months > MAX_MONTHS {
            Err(Iso8601DurationError::MonthsOutOfRange)
        } else if days > MAX_DAYS {
            Err(Iso8601DurationError::DaysOutOfRange)
        } else if microseconds > MAX_MICROSECONDS {
            Err(Iso8601DurationError::TimeOutOfRange)
        } else if months == MAX_MONTHS && days == MAX_DAYS && microseconds == MAX_MICROSECONDS {
            Err(Iso8601DurationError::AtEveryBound)
        } else {
            Ok(Iso8601Duration { months, days, microseconds })
        }
    }

    /// A duration of `months`, `days` and `microseconds` read back from the
    /// store, whose parts are signed.
    ///
    /// # Errors
    ///
    /// [`Iso8601DurationError::Negative`] when a part is below zero, and
    /// [`Iso8601DurationError::AtEveryBound`] when every part is at its bound.
    pub fn from_parts(months: i32, days: i32, microseconds: i64) -> Result<Iso8601Duration, Iso8601DurationError> {
        let (Ok(months), Ok(days), Ok(microseconds)) = (u32::try_from(months), u32::try_from(days), u64::try_from(microseconds)) else {
            return Err(Iso8601DurationError::Negative);
        };
        Iso8601Duration::new(months, days, microseconds)
    }

    /// A duration of `seconds`, as whole days and the rest in microseconds.
    #[must_use]
    pub fn from_seconds(seconds: u32) -> Iso8601Duration {
        Iso8601Duration {
            months: 0,
            days: seconds / SECONDS_PER_DAY,
            microseconds: u64::from(seconds % SECONDS_PER_DAY) * MICROSECONDS_PER_SECOND,
        }
    }

    /// The time from `earlier` to `later`, as whole days and the rest in
    /// microseconds, truncated to the microsecond; zero when `later` is
    /// before `earlier`.
    #[must_use]
    pub fn between(earlier: DateTime<Utc>, later: DateTime<Utc>) -> Iso8601Duration {
        let Ok(elapsed) = later.signed_duration_since(earlier).to_std() else {
            return Iso8601Duration::ZERO;
        };
        let (days, microseconds) = elapsed_days(elapsed);
        // Two instants lie fewer than `CHRONO_SPAN_DAYS` days apart, which the
        // compile-time assertion holds within `MAX_DAYS`, so the count fits.
        Iso8601Duration {
            months: 0,
            days: u32::try_from(days).unwrap_or(MAX_DAYS),
            microseconds,
        }
    }

    /// The whole months, a year counted as 12.
    #[must_use]
    pub const fn months(&self) -> u32 {
        self.months
    }

    /// The whole days, a week counted as 7 and a fraction of a month as 30
    /// days.
    #[must_use]
    pub const fn days(&self) -> u32 {
        self.days
    }

    /// The whole microseconds of hours, minutes and seconds.
    #[must_use]
    pub const fn microseconds(&self) -> u64 {
        self.microseconds
    }

    /// Whether every part is zero.
    #[must_use]
    pub const fn is_zero(&self) -> bool {
        self.months == 0 && self.days == 0 && self.microseconds == 0
    }

    /// Whether the duration has months, whose length depends on the instant
    /// they start from.
    #[must_use]
    pub const fn has_months(&self) -> bool {
        self.months != 0
    }

    /// The fixed length of a duration without months, a day lasting 24
    /// hours.
    ///
    /// [`None`] when the duration has months.
    #[must_use]
    pub fn to_std(&self) -> Option<Duration> {
        if self.has_months() {
            return None;
        }
        Duration::from_secs(u64::from(self.days) * u64::from(SECONDS_PER_DAY)).checked_add(Duration::from_micros(self.microseconds))
    }
}

impl TryFrom<Duration> for Iso8601Duration {
    type Error = Iso8601DurationError;

    /// `elapsed` as whole days and the rest in microseconds, its nanoseconds
    /// truncated.
    fn try_from(elapsed: Duration) -> Result<Iso8601Duration, Iso8601DurationError> {
        let (days, microseconds) = elapsed_days(elapsed);
        let days = u32::try_from(days).map_err(|_| Iso8601DurationError::DaysOutOfRange)?;
        Iso8601Duration::new(0, days, microseconds)
    }
}

/// `elapsed` as whole days of 24 hours and the microseconds of the rest, its
/// nanoseconds truncated.
fn elapsed_days(elapsed: Duration) -> (u64, u64) {
    let seconds = elapsed.as_secs();
    let seconds_per_day = u64::from(SECONDS_PER_DAY);
    (
        seconds / seconds_per_day,
        (seconds % seconds_per_day) * MICROSECONDS_PER_SECOND + u64::from(elapsed.subsec_micros()),
    )
}

impl FromStr for Iso8601Duration {
    type Err = Iso8601DurationError;

    fn from_str(text: &str) -> Result<Iso8601Duration, Iso8601DurationError> {
        match text.parse::<iso::Duration>() {
            Ok(duration) => carried(duration),
            Err(iso::ParseError::Syntax(error)) => Err(Iso8601DurationError::Malformed { position: error.position() }),
            Err(iso::ParseError::OutOfRange { .. }) => Err(Iso8601DurationError::NumberOutOfRange),
        }
    }
}

// `derive_more::Display` cannot regroup the parts into the components the
// canonical form writes.
impl fmt::Display for Iso8601Duration {
    /// The canonical ISO 8601 form of the parts, with a full stop as the
    /// decimal sign. The parts never ask for weeks or for a fraction before
    /// the seconds, which are the only components the builder refuses.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let time = self.microseconds;
        let seconds = Decimal::new(u128::from(time % MICROSECONDS_PER_MINUTE), MICROSECOND_DIGITS).map_err(|DecimalOutOfRange| fmt::Error)?;
        let written = iso::Duration::builder()
            .years(Decimal::from(self.months / MONTHS_PER_YEAR))
            .months(Decimal::from(self.months % MONTHS_PER_YEAR))
            .days(Decimal::from(self.days))
            .hours(Decimal::from(time / MICROSECONDS_PER_HOUR))
            .minutes(Decimal::from((time % MICROSECONDS_PER_HOUR) / MICROSECONDS_PER_MINUTE))
            .seconds(seconds)
            .build()
            .map_err(|_| fmt::Error)?;
        fmt::Display::fmt(&written, formatter)
    }
}
