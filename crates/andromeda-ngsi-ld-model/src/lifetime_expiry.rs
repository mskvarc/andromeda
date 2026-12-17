//! The instant an NGSI-LD lifetime ends.
//!
//! Snapshots (clause 5.13) and Entity Maps (clause 5.5.14) carry a lifetime
//! expressed as an ISO 8601 duration and derive an `expiresAt` instant from it.
//! A lifetime is held as months, days and microseconds, and [`expiry`] moves
//! its start as the temporal store moves an instant by a period: by the months
//! at once, the day held to the last day of a shorter month, then by the days,
//! then by the time. A month spans 28 to 31 days and a year 365 or 366, so only
//! the start gives the months a length.
//!
//! An `expiresAt` is a clause 4.6.3 `DateTime`, whose year has four digits, so
//! an end past [`NgsiLdDateTime::LATEST`] is reported as
//! [`LifetimeEnd::PastLatest`] rather than computed: each policy holds it to
//! its own limit (table 6.4.3.2-1 and clause 5.16.1.4 let the broker override
//! the requested lifetime).

use andromeda_ngsi_ld_lexicon::{
    duration::Iso8601Duration,
    time::{date_time::NgsiLdDateTime, resolution::to_microsecond},
};
use chrono::{DateTime, Months, TimeDelta, Utc};

/// Where a lifetime ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifetimeEnd {
    /// At this instant, at the microsecond, which a clause 4.6.3 `DateTime`
    /// spells.
    At(DateTime<Utc>),
    /// After [`NgsiLdDateTime::LATEST`], which no clause 4.6.3 `DateTime`
    /// spells.
    PastLatest,
}

impl LifetimeEnd {
    /// The instant the lifetime ends at, held to [`NgsiLdDateTime::LATEST`].
    #[must_use]
    pub const fn held_to_latest(self) -> DateTime<Utc> {
        match self {
            LifetimeEnd::At(instant) => instant,
            LifetimeEnd::PastLatest => NgsiLdDateTime::LATEST.get(),
        }
    }
}

/// The instant a lifetime starting at `start` and lasting `lifetime` ends.
///
/// The months are added at once, so `P1M` from 31 January lands on the last
/// day of February and `P3M` from 31 January on 30 April, then the days and
/// the time as a fixed offset.
///
/// An end after [`NgsiLdDateTime::LATEST`] is [`LifetimeEnd::PastLatest`],
/// however far past it the lifetime reaches.
#[must_use]
pub fn expiry(start: DateTime<Utc>, lifetime: &Iso8601Duration) -> LifetimeEnd {
    match end(start, lifetime) {
        Some(instant) if instant <= NgsiLdDateTime::LATEST.get() => LifetimeEnd::At(instant),
        Some(_) | None => LifetimeEnd::PastLatest,
    }
}

/// The instant a lifetime starting at `start` and lasting `lifetime` ends, or
/// `None` when it ends past the range of `DateTime<Utc>`.
fn end(start: DateTime<Utc>, lifetime: &Iso8601Duration) -> Option<DateTime<Utc>> {
    start
        .checked_add_months(Months::new(lifetime.months()))?
        .checked_add_signed(TimeDelta::try_days(i64::from(lifetime.days()))?)?
        .checked_add_signed(TimeDelta::microseconds(i64::try_from(lifetime.microseconds()).ok()?))
        .map(to_microsecond)
}

#[cfg(test)]
mod tests {
    use crate::lifetime_expiry::{LifetimeEnd, expiry};
    use andromeda_ngsi_ld_lexicon::{
        duration::Iso8601Duration,
        time::{date_time::NgsiLdDateTime, rendering::instant_text},
    };
    use chrono::{DateTime, TimeDelta, TimeZone, Utc};

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
            .single()
            .expect("valid test instant")
    }

    #[test]
    fn fixed_time_part_adds_exact_seconds() {
        let start = at(2020, 1, 1, 0, 0, 0);
        let lifetime: Iso8601Duration = "PT1H30M".parse().expect("valid duration");
        pretty_assertions::assert_eq!(expiry(start, &lifetime), LifetimeEnd::At(at(2020, 1, 1, 1, 30, 0)));
    }

    #[test]
    fn one_month_from_month_end_clamps_to_shorter_month() {
        let start = at(2021, 1, 31, 0, 0, 0);
        let lifetime: Iso8601Duration = "P1M".parse().expect("valid duration");
        // Calendar-aware: 31 January plus one month is the last day of February.
        pretty_assertions::assert_eq!(expiry(start, &lifetime), LifetimeEnd::At(at(2021, 2, 28, 0, 0, 0)));
    }

    #[test]
    fn multiple_months_advance_the_calendar_not_a_fixed_month_length() {
        let start = at(2021, 1, 1, 0, 0, 0);
        let lifetime: Iso8601Duration = "P3M".parse().expect("valid duration");
        // Three real months, so 1 April, not three times January's 31 days.
        pretty_assertions::assert_eq!(expiry(start, &lifetime), LifetimeEnd::At(at(2021, 4, 1, 0, 0, 0)));
    }

    /// The months are added at once, so the day is held to the last day of the
    /// month they land in, not of each month on the way.
    #[test]
    fn months_from_a_month_end_land_on_the_last_day_of_the_month_reached() {
        let start = at(2021, 1, 31, 0, 0, 0);
        let lifetime: Iso8601Duration = "P3M".parse().expect("valid duration");
        pretty_assertions::assert_eq!(expiry(start, &lifetime), LifetimeEnd::At(at(2021, 4, 30, 0, 0, 0)));
        let leap: Iso8601Duration = "P1M".parse().expect("valid duration");
        pretty_assertions::assert_eq!(expiry(at(2020, 1, 31, 0, 0, 0), &leap), LifetimeEnd::At(at(2020, 2, 29, 0, 0, 0)));
        let then_a_day: Iso8601Duration = "P1M1D".parse().expect("valid duration");
        pretty_assertions::assert_eq!(expiry(start, &then_a_day), LifetimeEnd::At(at(2021, 3, 1, 0, 0, 0)));
    }

    #[test]
    fn one_year_from_leap_day_clamps_to_non_leap_year() {
        let start = at(2020, 2, 29, 12, 0, 0);
        let lifetime: Iso8601Duration = "P1Y".parse().expect("valid duration");
        pretty_assertions::assert_eq!(expiry(start, &lifetime), LifetimeEnd::At(at(2021, 2, 28, 12, 0, 0)));
    }

    /// ISO 8601-1:2019 clause 3.1.2.18 note 2: a fraction of a month counts 30
    /// days, wherever the lifetime starts.
    #[test]
    fn a_fraction_of_a_month_lasts_fifteen_days_of_thirty() {
        let start = at(2001, 2, 1, 0, 0, 0);
        let lifetime: Iso8601Duration = "P0.5M".parse().expect("valid duration");
        pretty_assertions::assert_eq!(expiry(start, &lifetime), LifetimeEnd::At(at(2001, 2, 16, 0, 0, 0)));
    }

    #[test]
    fn a_day_count_past_the_twenty_four_bit_range_is_added_whole() {
        let start = at(2020, 1, 1, 0, 0, 0);
        let lifetime: Iso8601Duration = "P2900000D".parse().expect("valid duration");
        pretty_assertions::assert_eq!(expiry(start, &lifetime), LifetimeEnd::At(start + TimeDelta::days(2_900_000)));
    }

    #[test]
    fn mixed_calendar_and_fixed_parts_compose() {
        let start = at(2021, 1, 1, 0, 0, 0);
        let lifetime: Iso8601Duration = "P1Y2M10DT2H30M".parse().expect("valid duration");
        // 2021-01-01 + 14 months = 2022-03-01, then 10 days and 2h30m.
        pretty_assertions::assert_eq!(expiry(start, &lifetime), LifetimeEnd::At(at(2022, 3, 11, 2, 30, 0)));
    }

    #[test]
    fn a_nanosecond_start_yields_a_microsecond_expiry() {
        let start = at(2026, 10, 6, 13, 29, 28) + TimeDelta::nanoseconds(90_386);
        let lifetime: Iso8601Duration = "PT1H".parse().expect("valid duration");
        let LifetimeEnd::At(ends) = expiry(start, &lifetime) else {
            panic!("an hour from 2026 ends within year 9999");
        };
        pretty_assertions::assert_eq!(ends, at(2026, 10, 6, 14, 29, 28) + TimeDelta::microseconds(90));
        pretty_assertions::assert_eq!(instant_text(ends), "2026-10-06T14:29:28.000090Z");
    }

    #[test]
    fn zero_duration_returns_the_start_instant() {
        let start = at(2020, 6, 15, 8, 0, 0);
        let lifetime: Iso8601Duration = "PT0S".parse().expect("valid duration");
        pretty_assertions::assert_eq!(expiry(start, &lifetime), LifetimeEnd::At(start));
    }

    /// Past year 9999 and past the range of the date and time types alike.
    #[test]
    fn a_lifetime_ending_after_year_9999_ends_past_the_latest_instant() {
        let start = at(2026, 12, 8, 10, 0, 0);
        for lifetime in [
            "P10000Y",
            "P300000Y",
            "P178956970Y",
            "P120000M",
            "P3000000D",
            "P16777217D",
            "PT300000000000S",
            "P7973Y1M",
        ] {
            let lifetime: Iso8601Duration = lifetime.parse().expect("valid duration");
            pretty_assertions::assert_eq!(expiry(start, &lifetime), LifetimeEnd::PastLatest, "{lifetime}");
        }
    }

    #[test]
    fn a_lifetime_ending_on_the_latest_instant_ends_there_and_one_a_second_longer_past_it() {
        let start = NgsiLdDateTime::LATEST.get() - TimeDelta::hours(1);
        let to_latest: Iso8601Duration = "PT1H".parse().expect("valid duration");
        pretty_assertions::assert_eq!(expiry(start, &to_latest), LifetimeEnd::At(NgsiLdDateTime::LATEST.get()));
        let past_latest: Iso8601Duration = "PT1H1S".parse().expect("valid duration");
        pretty_assertions::assert_eq!(expiry(start, &past_latest), LifetimeEnd::PastLatest);
    }

    #[test]
    fn an_end_past_the_latest_instant_is_held_to_it_and_one_within_kept() {
        pretty_assertions::assert_eq!(LifetimeEnd::PastLatest.held_to_latest(), NgsiLdDateTime::LATEST.get());
        let within = at(2027, 1, 1, 0, 0, 0);
        pretty_assertions::assert_eq!(LifetimeEnd::At(within).held_to_latest(), within);
    }
}
