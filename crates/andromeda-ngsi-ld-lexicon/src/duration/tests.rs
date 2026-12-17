use crate::duration::{Iso8601Duration, error::Iso8601DurationError};
use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use pretty_assertions::assert_eq;
use proptest::prelude::*;
use sonic_rs::error::Category;
use std::time::Duration;

fn parsed(text: &str) -> Iso8601Duration {
    text.parse().unwrap_or_else(|error| panic!("{text} is an ISO 8601 duration: {error}"))
}

fn parts(duration: Iso8601Duration) -> (u32, u32, u64) {
    (duration.months(), duration.days(), duration.microseconds())
}

fn refused(text: &str) -> Iso8601DurationError {
    text.parse::<Iso8601Duration>().expect_err(text)
}

#[test]
fn a_duration_is_written_back_normalized_from_its_parts() {
    for (text, written) in [
        ("P3Y6M4DT12H30M5S", "P3Y6M4DT12H30M5S"),
        ("P1Y2M10DT2H30M", "P1Y2M10DT2H30M"),
        ("PT1H30M", "PT1H30M"),
        ("PT90M", "PT1H30M"),
        ("PT3600S", "PT1H"),
        ("PT36H", "PT36H"),
        ("P14M", "P1Y2M"),
        ("P12M", "P1Y"),
        ("P2W", "P14D"),
        ("P1.5W", "P10DT12H"),
        ("P1.5D", "P1DT12H"),
        ("P0.5M", "P15D"),
        ("P1.75M", "P1M22DT12H"),
        ("P0.5Y", "P6M"),
        ("P0.1Y", "P1M6D"),
        ("P1.5Y", "P1Y6M"),
        ("PT0,5S", "PT0.5S"),
        ("P1,25D", "P1DT6H"),
        ("PT7.50S", "PT7.5S"),
        ("PT5.0S", "PT5S"),
        ("PT1.0000000000S", "PT1S"),
        ("P1DT0S", "P1D"),
        ("P01D", "P1D"),
        ("PT0.5M", "PT30S"),
        ("P16777217D", "P16777217D"),
        ("PT1.234567S", "PT1.234567S"),
        ("PT0.000001S", "PT0.000001S"),
        ("P0.00000001D", "PT0.000864S"),
        ("PT0.00000001H", "PT0.000036S"),
        ("P2147483647D", "P2147483647D"),
        ("P2147483647.5D", "P2147483647DT12H"),
        ("P178956970Y", "P178956970Y"),
        ("PT2562047788H", "PT2562047788H"),
        ("PT9223372036854.775807S", "PT2562047788H54.775807S"),
        ("P71582788.9M", "P5965232Y4M27D"),
        ("P2147483647.5M", "P178956970Y7M15D"),
        ("P306783378W", "P2147483646D"),
        ("P0.000000001Y", "PT0.031104S"),
    ] {
        let duration = parsed(text);
        assert_eq!(duration.to_string(), written, "{text}");
        assert_eq!(parsed(written), duration, "{written} reads back as {text}");
    }
}

#[test]
fn a_fraction_carries_down_to_the_next_part_exactly() {
    assert_eq!(parts(parsed("P0.1Y")), (1, 6, 0));
    assert_eq!(parts(parsed("P1.75M")), (1, 22, 43_200_000_000));
    assert_eq!(parts(parsed("P1.5W")), (0, 10, 43_200_000_000));
    assert_eq!(parts(parsed("PT36H")), (0, 0, 129_600_000_000));
    assert_eq!(parts(parsed("P0.000000001Y")), (0, 0, 31_104));
}

#[test]
fn every_zero_spelling_is_zero_and_writes_back_as_pt0s() {
    for text in ["PT0S", "P0D", "P0Y", "PT0H0M0S", "P0W", "PT0.0S", "PT0,0S"] {
        let zero = parsed(text);
        assert!(zero.is_zero(), "{text}");
        assert_eq!(zero.to_string(), "PT0S", "{text}");
    }
    assert_eq!(Iso8601Duration::ZERO.to_string(), "PT0S");
    assert_eq!(Iso8601Duration::ZERO.to_std(), Some(Duration::ZERO));
}

/// ISO 8601-1:2019 clause 5.5.2.3: a fraction only on the lowest component,
/// a digit on both sides of the decimal sign, no sign, and weeks alone.
#[test]
fn a_text_outside_the_grammar_is_refused_where_it_leaves_it() {
    for (text, position) in [
        ("", 0),
        ("P", 1),
        ("PT", 2),
        ("P1DT", 4),
        ("1D", 0),
        ("p1D", 0),
        ("P1d", 2),
        ("PT-5S", 2),
        ("P+1D", 1),
        ("-P1D", 0),
        ("P1e3D", 2),
        ("PTinfS", 2),
        ("PTNaNS", 2),
        ("PT.5S", 2),
        ("PT5.S", 4),
        ("PT,5S", 2),
        ("P1.5DT2H", 5),
        ("PT1.5H30M", 6),
        ("P0.5Y1M", 5),
        ("P1.5M2D", 5),
        ("P1W2D", 3),
        ("P1WT1H", 3),
        ("P1D1M", 3),
        ("PT1S1M", 4),
        ("P1H", 2),
        ("PT1D", 3),
        ("P1Y1Y", 4),
        ("P0001-02-03T04:05:06", 5),
        (" P1D", 0),
        ("P1D ", 3),
    ] {
        assert_eq!(refused(text), Iso8601DurationError::Malformed { position }, "{text}");
    }
}

#[test]
fn a_part_past_its_bound_is_refused_naming_the_part() {
    for (text, error) in [
        ("P2147483648M", Iso8601DurationError::MonthsOutOfRange),
        ("P178956971Y", Iso8601DurationError::MonthsOutOfRange),
        ("P2147483648.5M", Iso8601DurationError::MonthsOutOfRange),
        ("P178956971YT0.0000001S", Iso8601DurationError::MonthsOutOfRange),
        ("P2147483648D", Iso8601DurationError::DaysOutOfRange),
        ("P306783379W", Iso8601DurationError::DaysOutOfRange),
        ("PT2562047789H", Iso8601DurationError::TimeOutOfRange),
        ("PT9223372036854.775808S", Iso8601DurationError::TimeOutOfRange),
        ("P2147483647M2147483647DT9223372036854.775807S", Iso8601DurationError::AtEveryBound),
        ("P340282366920938463463374607431768211456D", Iso8601DurationError::NumberOutOfRange),
    ] {
        assert_eq!(refused(text), error, "{text}");
    }
    let thirty_nine_fractional_digits = format!("PT0.{}1S", "0".repeat(38));
    assert_eq!(refused(&thirty_nine_fractional_digits), Iso8601DurationError::NumberOutOfRange);
}

#[test]
fn a_duration_one_microsecond_short_of_every_bound_is_held() {
    let longest = parsed("P2147483647M2147483647DT9223372036854.775806S");
    assert_eq!(parts(longest), (2_147_483_647, 2_147_483_647, 9_223_372_036_854_775_806));
    assert_eq!(parsed(&longest.to_string()), longest);
}

#[test]
fn a_part_finer_than_a_microsecond_is_refused() {
    let thirty_eight_fractional_digits = format!("PT0.{}1S", "0".repeat(37));
    let thirty_eight_nines = format!("PT0.{}S", "9".repeat(38));
    for text in [
        "PT0.0000001S",
        "PT1.0000005S",
        "P0.0000000001D",
        "P0.0000000000001Y",
        thirty_eight_fractional_digits.as_str(),
        thirty_eight_nines.as_str(),
    ] {
        assert_eq!(refused(text), Iso8601DurationError::FinerThanMicrosecond, "{text}");
    }
}

#[test]
fn durations_are_equal_when_their_parts_are() {
    assert_eq!(parsed("PT90M"), parsed("PT1H30M"));
    assert_eq!(parsed("P2W"), parsed("P14D"));
    assert_eq!(parsed("P12M"), parsed("P1Y"));
    assert_ne!(parsed("P1D"), parsed("PT24H"));
}

#[test]
fn only_a_duration_without_months_has_a_fixed_length() {
    assert_eq!(parsed("P1DT1H1M1.5S").to_std(), Some(Duration::from_millis(90_061_500)));
    assert_eq!(parsed("P2W").to_std(), Some(Duration::from_hours(14 * 24)));
    assert_eq!(parsed("PT0.000001S").to_std(), Some(Duration::from_micros(1)));
    assert_eq!(parsed("P1M").to_std(), None);
    assert_eq!(parsed("P1Y").to_std(), None);
    let longest_fixed = Duration::from_hours(2_147_483_647 * 24 + 2_562_047_788);
    assert_eq!(parsed("P2147483647DT2562047788H").to_std(), Some(longest_fixed));
}

#[test]
fn an_elapsed_time_is_held_as_days_and_microseconds_truncated() {
    assert_eq!(
        Iso8601Duration::try_from(Duration::from_secs(3_600)).map(|duration| duration.to_string()),
        Ok("PT1H".to_owned())
    );
    assert_eq!(
        Iso8601Duration::try_from(Duration::from_hours(30 * 24)).map(|duration| duration.to_string()),
        Ok("P30D".to_owned())
    );
    assert_eq!(
        Iso8601Duration::try_from(Duration::new(1, 1_500)).map(|duration| duration.to_string()),
        Ok("PT1.000001S".to_owned())
    );
    assert_eq!(
        Iso8601Duration::try_from(Duration::from_hours(2_147_483_648 * 24)),
        Err(Iso8601DurationError::DaysOutOfRange)
    );
}

#[test]
fn a_count_of_seconds_is_held_as_days_and_microseconds() {
    assert_eq!(Iso8601Duration::from_seconds(3_600).to_string(), "PT1H");
    assert_eq!(Iso8601Duration::from_seconds(90_061).to_string(), "P1DT1H1M1S");
    assert_eq!(Iso8601Duration::from_seconds(u32::MAX).to_string(), "P49710DT6H28M15S");
}

fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second).single().expect("a valid instant")
}

#[test]
fn the_time_between_two_instants_is_held_to_the_microsecond() {
    let earlier = at(2026, 1, 1, 0, 0, 0);
    let later = earlier + TimeDelta::days(2) + TimeDelta::hours(3) + TimeDelta::minutes(4) + TimeDelta::milliseconds(5_250);
    assert_eq!(Iso8601Duration::between(earlier, later).to_string(), "P2DT3H4M5.25S");
    assert_eq!(Iso8601Duration::between(later, earlier), Iso8601Duration::ZERO);
    let just_past_a_microsecond = earlier + TimeDelta::nanoseconds(1_000_001_500);
    assert_eq!(Iso8601Duration::between(earlier, just_past_a_microsecond).to_string(), "PT1.000001S");
}

#[test]
fn the_whole_range_of_instants_lies_within_the_days_bound() {
    let widest = Iso8601Duration::between(DateTime::<Utc>::MIN_UTC, DateTime::<Utc>::MAX_UTC);
    let expected_days = (DateTime::<Utc>::MAX_UTC - DateTime::<Utc>::MIN_UTC).num_days();
    assert_eq!(i64::from(widest.days()), expected_days);
    assert!(widest.days() < 2_147_483_647);
}

#[test]
fn parts_read_back_from_the_store_are_held_when_none_is_negative() {
    assert_eq!(
        Iso8601Duration::from_parts(14, 3, 3_600_000_000).map(|duration| duration.to_string()),
        Ok("P1Y2M3DT1H".to_owned())
    );
    assert_eq!(Iso8601Duration::from_parts(0, 0, 0), Ok(Iso8601Duration::ZERO));
    for (months, days, microseconds) in [(-1, 0, 0), (0, -1, 0), (0, 0, -1)] {
        assert_eq!(
            Iso8601Duration::from_parts(months, days, microseconds),
            Err(Iso8601DurationError::Negative),
            "({months}, {days}, {microseconds})"
        );
    }
    assert_eq!(
        Iso8601Duration::from_parts(i32::MAX, i32::MAX, i64::MAX),
        Err(Iso8601DurationError::AtEveryBound)
    );
    assert!(Iso8601Duration::from_parts(i32::MAX, i32::MAX, i64::MAX - 1).is_ok());
}

proptest! {
    #[test]
    fn every_held_duration_reads_back_from_its_text(months in 0..=i32::MAX, days in 0..=i32::MAX, microseconds in 0..i64::MAX) {
        let duration = Iso8601Duration::from_parts(months, days, microseconds).expect("parts within their bounds");
        prop_assert_eq!(parsed(&duration.to_string()), duration);
    }
}

#[test]
fn a_duration_is_a_json_string_read_only_when_the_grammar_admits_it() {
    for (text, written) in [("\"PT0S\"", "\"PT0S\""), ("\"PT0,5S\"", "\"PT0.5S\"")] {
        let read: Iso8601Duration = sonic_rs::from_str(text).expect("a duration deserializes");
        assert_eq!(sonic_rs::to_string(&read).expect("serializes"), written);
    }
    for refused in ["\"P\"", "\"\"", "\"5 minutes\""] {
        let error = sonic_rs::from_str::<Iso8601Duration>(refused).expect_err("no duration");
        assert_eq!(error.classify(), Category::TypeUnmatched, "{refused}");
    }
}

#[test]
fn every_refusal_names_its_bound() {
    for (error, message) in [
        (Iso8601DurationError::Malformed { position: 2 }, "not an ISO 8601 duration at position 2"),
        (
            Iso8601DurationError::NumberOutOfRange,
            "an ISO 8601 duration number has more than 38 fractional digits or exceeds 2^128 - 1",
        ),
        (
            Iso8601DurationError::MonthsOutOfRange,
            "an ISO 8601 duration holds at most 2147483647 months, a year counted as 12",
        ),
        (
            Iso8601DurationError::DaysOutOfRange,
            "an ISO 8601 duration holds at most 2147483647 days, a week counted as 7 and a fraction of a month as 30 days",
        ),
        (
            Iso8601DurationError::TimeOutOfRange,
            "an ISO 8601 duration holds at most 9223372036854775807 microseconds of time",
        ),
        (
            Iso8601DurationError::AtEveryBound,
            "an ISO 8601 duration may not hold 2147483647 months, 2147483647 days and 9223372036854775807 microseconds of time at once",
        ),
        (
            Iso8601DurationError::FinerThanMicrosecond,
            "an ISO 8601 duration is held to the microsecond, and a part of this one is finer",
        ),
        (Iso8601DurationError::Negative, "an ISO 8601 duration has no part below zero"),
    ] {
        assert_eq!(error.to_string(), message);
    }
}
