//! The microsecond resolution every instant and time of day is held at.
//!
//! Clause 4.6.3 caps a written fraction at six digits and PostgreSQL
//! `TIMESTAMPTZ` stores microseconds, so a microsecond is the finest unit the
//! broker accepts, stores and renders. Text finer than that is refused by the
//! reader in [`crate::time::lexical`]; a value the broker produces itself (a
//! clock reading, a computed expiry) can be finer, and is brought to the
//! microsecond here, truncating so the result is never later than the value
//! given.

use chrono::SubsecRound;

/// The fractional-second digits of the microsecond resolution.
const MICROSECOND_DIGITS: u16 = 6;

/// `value` with any sub-microsecond remainder discarded.
///
/// Truncation works on the nanosecond field, which is never negative, so the
/// result is never later than `value` on either side of the epoch, and a value
/// already at the microsecond is returned unchanged.
#[must_use]
pub fn to_microsecond<T: SubsecRound>(value: T) -> T {
    value.trunc_subsecs(MICROSECOND_DIGITS)
}

#[cfg(test)]
mod tests {
    use crate::time::resolution::to_microsecond;
    use chrono::{DateTime, TimeDelta, Timelike, Utc};
    use proptest::prelude::*;

    /// Truncation never moves an instant later, moves it by less than a
    /// microsecond, leaves no sub-microsecond digit and is idempotent.
    fn truncates_once_and_towards_the_past(instant: DateTime<Utc>) {
        let truncated = to_microsecond(instant);
        assert!(truncated <= instant, "{truncated} is later than {instant}");
        assert!(instant - truncated < TimeDelta::microseconds(1), "{instant} moved by a microsecond or more");
        pretty_assertions::assert_eq!(to_microsecond(truncated), truncated);
        pretty_assertions::assert_eq!(truncated.nanosecond() % 1_000, 0);
    }

    #[test]
    fn a_fixed_instant_truncated_twice_is_truncated_once_and_never_later() {
        truncates_once_and_towards_the_past(DateTime::UNIX_EPOCH + TimeDelta::nanoseconds(987_654_321));
    }

    proptest! {
        #[test]
        fn an_instant_truncated_twice_is_truncated_once_and_never_later(
            seconds in -62_000_000_000_i64..253_000_000_000_i64,
            nanoseconds in 0_u32..1_000_000_000_u32,
        ) {
            let instant = DateTime::from_timestamp(seconds, nanoseconds).expect("an instant within the range of the date and time types");
            truncates_once_and_towards_the_past(instant);
        }
    }

    #[test]
    fn a_nanosecond_instant_is_truncated_to_its_microsecond() {
        let instant = DateTime::UNIX_EPOCH + TimeDelta::nanoseconds(1_234_567_891);
        pretty_assertions::assert_eq!(to_microsecond(instant).nanosecond(), 234_567_000);
    }

    #[test]
    fn an_instant_before_the_epoch_is_truncated_towards_the_past() {
        let instant = DateTime::UNIX_EPOCH - TimeDelta::nanoseconds(500);
        pretty_assertions::assert_eq!(to_microsecond(instant), DateTime::UNIX_EPOCH - TimeDelta::microseconds(1));
    }
}
