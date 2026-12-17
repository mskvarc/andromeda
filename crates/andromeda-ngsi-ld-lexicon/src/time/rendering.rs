//! The text the broker writes for an instant, a time of day or a date it holds.
//!
//! An instant has one spelling wherever the broker emits it: in a response, a
//! notification, a header, a forwarded request, a stored document or a
//! re-serialised `q`. It is UTC, ends in the literal `Z`, and carries exactly
//! the sub-second precision the instant has at the microsecond: none for a
//! whole second, three digits for a whole millisecond, six otherwise. Clause
//! 4.6.3 admits "one or more fractional digits, up to a maximum of six" and
//! fixes no single spelling, and the minimal one is what reproduces the
//! whole-second and millisecond spellings clients write, which the
//! conformance tests compare byte for byte.
//!
//! A time of day has the same minimal spelling where it is written back as
//! text a client reads, and a second, fixed-width spelling where the broker
//! stores it to order by: always six digits, so byte-wise order over the
//! stored text is chronological order.

use crate::time::{instant_spelling::InstantSpelling, lexical::MAX_FRACTIONAL_DIGITS, resolution::to_microsecond};
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};

/// The spelling of an instant, at the microsecond: `2024-06-15T12:30:00Z`,
/// `...:00.750Z` or `...:00.123456Z`.
///
/// A finer instant (a clock reading carries nanoseconds) is spelled at the
/// microsecond it is stored at, so an answer written before storage and one
/// read back after agree. The instant is the broker's clock, one derived from
/// it, a stamp the store wrote from it, or an [`NgsiLdDateTime`]: an instant
/// outside the years 0000 to 9999 would be spelled with a signed year, which
/// is no clause 4.6.3 `DateTime`.
///
/// [`NgsiLdDateTime`]: crate::time::date_time::NgsiLdDateTime
#[must_use]
pub fn instant_text(instant: DateTime<Utc>) -> String {
    InstantSpelling::of(instant).to_string()
}

/// The spelling of an instant written with `fractional_digits` digits after
/// the decimal point: `2024-06-15T12:30:00Z` for none, `...:00.5Z` for one,
/// `...:00.500Z` for three.
///
/// The instant is held at the microsecond, so no more than six digits carry
/// anything; a digit the instant does not reach is written as zero.
pub(crate) fn instant_text_at_width(instant: DateTime<Utc>, fractional_digits: u8) -> String {
    let instant = to_microsecond(instant);
    let whole = instant.format("%Y-%m-%dT%H:%M:%S");
    let width = usize::from(fractional_digits).min(MAX_FRACTIONAL_DIGITS);
    if width == 0 {
        return format!("{whole}Z");
    }
    let scale = (width..MAX_FRACTIONAL_DIGITS).fold(1_u32, |scale, _| scale * 10);
    let fraction = instant.timestamp_subsec_micros() / scale;
    format!("{whole}.{fraction:0width$}Z")
}

/// The spelling of a time of day a client reads, at the microsecond:
/// `12:00:00Z`, `12:00:00.250Z` or `12:00:00.123456Z`.
#[must_use]
pub fn time_of_day_text(time: NaiveTime) -> String {
    to_microsecond(time).format("%H:%M:%S%.fZ").to_string()
}

/// The fixed-width spelling of a time of day the broker stores and orders by:
/// always six fractional digits, `12:00:00.000000Z`.
pub(crate) fn fixed_width_time_of_day_text(time: NaiveTime) -> String {
    to_microsecond(time).format("%H:%M:%S%.6fZ").to_string()
}

/// The spelling of a date, `2026-04-12`, which clause 4.6.3 fixes at one.
pub(crate) fn date_text(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use crate::time::rendering::{date_text, fixed_width_time_of_day_text, instant_text, time_of_day_text};
    use chrono::{DateTime, NaiveDate, NaiveTime, TimeDelta, TimeZone, Utc};

    fn noon() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2024, 6, 15, 12, 30, 0).single().expect("a valid instant")
    }

    /// No fraction for a whole second, three digits for a whole millisecond,
    /// six for any other microsecond; clause 4.6.3 admits six digits at most,
    /// so a nanosecond reading is spelled at its microsecond.
    #[test]
    fn an_instant_is_spelled_with_the_fraction_its_microsecond_needs() {
        for (offset, spelled) in [
            (TimeDelta::zero(), "2024-06-15T12:30:00Z"),
            (TimeDelta::milliseconds(750), "2024-06-15T12:30:00.750Z"),
            (TimeDelta::milliseconds(500), "2024-06-15T12:30:00.500Z"),
            (TimeDelta::milliseconds(1), "2024-06-15T12:30:00.001Z"),
            (TimeDelta::microseconds(1), "2024-06-15T12:30:00.000001Z"),
            (TimeDelta::microseconds(123_456), "2024-06-15T12:30:00.123456Z"),
            (TimeDelta::microseconds(90), "2024-06-15T12:30:00.000090Z"),
            (TimeDelta::microseconds(1_010), "2024-06-15T12:30:00.001010Z"),
            (TimeDelta::nanoseconds(90_386), "2024-06-15T12:30:00.000090Z"),
            (TimeDelta::nanoseconds(123_000_999), "2024-06-15T12:30:00.123Z"),
            (TimeDelta::nanoseconds(999), "2024-06-15T12:30:00Z"),
        ] {
            pretty_assertions::assert_eq!(instant_text(noon() + offset), spelled, "{offset}");
        }
    }

    #[test]
    fn a_time_of_day_a_client_reads_carries_its_minimal_fraction() {
        for (nano, spelled) in [(0, "12:00:00Z"), (250_000_000, "12:00:00.250Z"), (123_456_789, "12:00:00.123456Z")] {
            let time = NaiveTime::from_hms_nano_opt(12, 0, 0, nano).expect("a time of day");
            pretty_assertions::assert_eq!(time_of_day_text(time), spelled);
        }
    }

    #[test]
    fn a_stored_time_of_day_always_carries_six_digits() {
        for (nano, spelled) in [(0, "12:00:00.000000Z"), (500_000_999, "12:00:00.500000Z")] {
            let time = NaiveTime::from_hms_nano_opt(12, 0, 0, nano).expect("a time of day");
            pretty_assertions::assert_eq!(fixed_width_time_of_day_text(time), spelled);
        }
    }

    #[test]
    fn a_date_is_zero_padded() {
        for ((year, month, day), spelled) in [((26, 4, 2), "0026-04-02"), ((0, 1, 1), "0000-01-01"), ((9999, 12, 31), "9999-12-31")] {
            let date = NaiveDate::from_ymd_opt(year, month, day).expect("a date");
            pretty_assertions::assert_eq!(date_text(date), spelled);
        }
    }
}
