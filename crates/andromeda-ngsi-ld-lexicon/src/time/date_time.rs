//! The NGSI-LD `DateTime` (ETSI GS CIM 009 v1.9.1 clause 4.6.3): an instant in UTC at the microsecond.
//!
//! Every text that names an instant reaches the broker through [`NgsiLdDateTime`]'s
//! [`FromStr`]: a `DateTime` Property value, `observedAt`, `expiresAt`, the
//! `timeAt` and `endTimeAt` of a temporal query or deletion, the instants of a
//! Subscription, a Context Source Registration, a Snapshot or an `EntityMap`, a
//! notification's `notifiedAt`, a `Content-Range` bound, an aggregation period
//! a peer answers with. The rules are the clause's and nothing else: the form
//! `YYYY-MM-DDThh:mm:ss[.ffffff]Z` read by [`crate::time::lexical`], the
//! literal `Z` and never an offset (`+00:00` included), at most six fractional
//! digits and never a truncated seventh, a comma accepted for the decimal point.
//!
//! An instant the broker produces itself is brought to the same resolution by
//! [`NgsiLdDateTime::normalise`], which truncates rather than refuses because
//! no client wrote the extra digits.
//!
//! The clause writes the year in four digits, so every value lies between
//! [`NgsiLdDateTime::EARLIEST`] and [`NgsiLdDateTime::LATEST`], a range well
//! inside what PostgreSQL `TIMESTAMPTZ` stores. An instant the broker computes
//! outside it is refused with [`NgsiLdDateTimeError::OutOfRange`] rather than
//! clamped; a lifetime's end past the latest is held to it by the policy that
//! computes it.

use crate::{
    parsed_text::ParsedText,
    time::{
        instant_spelling::InstantSpelling,
        lexical::{self, DateComponents, LexicalError, TimeComponents},
        resolution::to_microsecond,
    },
};
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use derive_more::{AsRef, Deref, Display};
use serde::Deserialize;
use std::str::FromStr;
use thiserror::Error;

/// Why a text or an instant is not an NGSI-LD `DateTime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NgsiLdDateTimeError {
    /// The text is not written in the clause 4.6.3 `DateTime` form.
    #[error("NGSI-LD DateTime value {0}")]
    Lexical(#[from] LexicalError),
    /// The text is written in the form but names no calendar instant (a
    /// thirteenth month, a thirtieth of February, a twenty-fifth hour), or an
    /// instant the broker computed lies outside the years the form spells.
    #[error("NGSI-LD DateTime value names no instant the broker can store")]
    OutOfRange,
}

/// An NGSI-LD `DateTime`: a UTC instant at microsecond resolution, inside the
/// storable range.
///
/// [`Display`] spells it as every instant the broker emits is spelled
/// ([`InstantSpelling`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, AsRef, Deref, Display, Deserialize)]
#[display("{}", InstantSpelling::of(*_0))]
#[serde(try_from = "ParsedText<Self>")]
pub struct NgsiLdDateTime(DateTime<Utc>);

impl NgsiLdDateTime {
    /// The first instant the clause 4.6.3 form spells, `0000-01-01T00:00:00Z`.
    pub const EARLIEST: NgsiLdDateTime = match NaiveDate::from_ymd_opt(0, 1, 1) {
        Some(day) => NgsiLdDateTime(NaiveDateTime::new(day, NaiveTime::MIN).and_utc()),
        // Never taken: the first of January of year 0 is a calendar day, and a
        // test pins the spelling of the constant.
        None => NgsiLdDateTime(DateTime::<Utc>::MIN_UTC),
    };

    /// The last instant the clause 4.6.3 form spells,
    /// `9999-12-31T23:59:59.999999Z`: the form writes the year in four digits.
    pub const LATEST: NgsiLdDateTime = match (NaiveDate::from_ymd_opt(9999, 12, 31), NaiveTime::from_hms_micro_opt(23, 59, 59, 999_999)) {
        (Some(day), Some(time)) => NgsiLdDateTime(NaiveDateTime::new(day, time).and_utc()),
        // Never taken: both components are calendar values, and a test pins
        // the spelling of the constant.
        (Some(_) | None, Some(_) | None) => NgsiLdDateTime(DateTime::<Utc>::MAX_UTC),
    };

    /// The instant.
    #[must_use]
    pub const fn get(self) -> DateTime<Utc> {
        self.0
    }

    /// The instant the components of a written `DateTime` name.
    ///
    /// # Errors
    ///
    /// Returns [`NgsiLdDateTimeError::OutOfRange`] when the components name no
    /// calendar instant, or one the broker cannot store.
    pub(crate) fn from_components(date: DateComponents, time: TimeComponents) -> Result<NgsiLdDateTime, NgsiLdDateTimeError> {
        let day = NaiveDate::from_ymd_opt(date.year, date.month, date.day).ok_or(NgsiLdDateTimeError::OutOfRange)?;
        let clock = NaiveTime::from_hms_micro_opt(time.hour, time.minute, time.second, time.microsecond).ok_or(NgsiLdDateTimeError::OutOfRange)?;
        NgsiLdDateTime::normalise(day.and_time(clock).and_utc())
    }

    /// Bring an instant the broker produced itself to microsecond resolution.
    ///
    /// Not reachable from text: [`FromStr`] refuses a seventh fractional digit
    /// rather than discarding it.
    ///
    /// # Errors
    ///
    /// Returns [`NgsiLdDateTimeError::OutOfRange`] when the instant lies
    /// outside the years the form spells.
    pub fn normalise(instant: DateTime<Utc>) -> Result<NgsiLdDateTime, NgsiLdDateTimeError> {
        let truncated = to_microsecond(instant);
        if truncated < NgsiLdDateTime::EARLIEST.0 || truncated > NgsiLdDateTime::LATEST.0 {
            return Err(NgsiLdDateTimeError::OutOfRange);
        }
        Ok(NgsiLdDateTime(truncated))
    }
}

// Validating parser: the clause 4.6.3 grammar and the calendar check are steps
// no derive expresses, and `derive_more::FromStr` would delegate to `chrono`'s
// own RFC 3339 reader, which admits offsets, lowercase designators and
// nanoseconds.
impl FromStr for NgsiLdDateTime {
    type Err = NgsiLdDateTimeError;

    fn from_str(text: &str) -> Result<NgsiLdDateTime, NgsiLdDateTimeError> {
        let (date, time) = lexical::date_time(text)?;
        NgsiLdDateTime::from_components(date, time)
    }
}

crate::impl_try_from_parsed_text!(NgsiLdDateTime);

#[cfg(test)]
mod tests {
    use crate::time::{
        date_time::{NgsiLdDateTime, NgsiLdDateTimeError},
        lexical::LexicalError,
    };
    use chrono::{DateTime, NaiveDate, NaiveTime, TimeDelta, Timelike, Utc};
    use sonic_rs::error::Category;

    /// Midnight UTC on a calendar date.
    fn utc_at(year: i32, month: u32, day: u32) -> DateTime<Utc> {
        NaiveDate::from_ymd_opt(year, month, day)
            .expect("the test names a valid calendar date")
            .and_time(NaiveTime::MIN)
            .and_utc()
    }

    fn refusal(text: &str) -> NgsiLdDateTimeError {
        text.parse::<NgsiLdDateTime>().expect_err("the text is refused")
    }

    #[test]
    fn six_fractional_digits_are_accepted_at_the_microsecond() {
        let parsed: NgsiLdDateTime = "2026-07-25T10:00:00.123456Z".parse().expect("six digits");
        pretty_assertions::assert_eq!(parsed.get().nanosecond(), 123_456_000);
        pretty_assertions::assert_eq!(parsed.to_string(), "2026-07-25T10:00:00.123456Z");
    }

    /// Clause 4.6.3 caps the fraction at "a maximum of six" digits; a seventh is
    /// refused, never rounded or truncated into a different instant.
    #[test]
    fn a_seventh_fractional_digit_is_refused() {
        for text in ["2026-07-25T10:00:00.1234569Z", "1970-01-01T00:00:00.999999999Z", "1969-12-31T23:59:59.0000005Z"] {
            pretty_assertions::assert_eq!(refusal(text), NgsiLdDateTimeError::Lexical(LexicalError::TooManyFractionalDigits), "{text}");
        }
    }

    /// Clause 4.6.3: "reduced representations are not permitted".
    #[test]
    fn a_reduced_representation_is_refused() {
        for text in ["2026-07-25T10:00Z", "2026-07-25T10:00:00", "2026-07-25", "not-a-timestamp"] {
            pretty_assertions::assert_eq!(refusal(text), NgsiLdDateTimeError::Lexical(LexicalError::Malformed), "{text}");
        }
    }

    /// Clause 4.6.3: "In requests, also a comma instead of a decimal point may
    /// be used as separator for compatibility reasons."
    #[test]
    fn a_comma_separator_names_the_same_instant_and_is_spelled_with_a_point() {
        let comma: NgsiLdDateTime = "2026-07-25T10:00:00,123456Z".parse().expect("a comma separator");
        let point: NgsiLdDateTime = "2026-07-25T10:00:00.123456Z".parse().expect("a decimal point");
        pretty_assertions::assert_eq!(comma, point);
        pretty_assertions::assert_eq!(comma.to_string(), "2026-07-25T10:00:00.123456Z");
    }

    #[test]
    fn a_broker_instant_is_truncated_to_the_microsecond() {
        let instant = utc_at(2026, 7, 25) + TimeDelta::nanoseconds(123_456_789);
        pretty_assertions::assert_eq!(NgsiLdDateTime::normalise(instant).map(|value| value.get().nanosecond()), Ok(123_456_000));
    }

    /// Clause 4.6.3: the trailing component "shall always be equal to the
    /// character 'Z'"; `+00:00` names the same instant and is still refused.
    #[test]
    fn an_offset_or_a_lowercase_designator_is_refused() {
        for text in ["2026-07-25T12:00:00.5+02:00", "2026-07-25T12:00:00+00:00", "2026-07-25T12:00:00z"] {
            pretty_assertions::assert_eq!(refusal(text), NgsiLdDateTimeError::Lexical(LexicalError::ZoneDesignator), "{text}");
        }
    }

    /// A malformed value is a client syntax error; one written in the form that
    /// names no instant is a well-formed value the broker cannot hold.
    #[test]
    fn a_field_outside_its_calendar_range_is_out_of_range() {
        for text in [
            "2026-13-01T00:00:00Z",
            "2026-02-30T00:00:00Z",
            "2025-02-29T00:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-01-01T12:60:00Z",
            "2026-01-01T12:00:60Z",
        ] {
            pretty_assertions::assert_eq!(refusal(text), NgsiLdDateTimeError::OutOfRange, "{text}");
        }
    }

    /// Clause 4.6.3 writes the year in four digits.
    #[test]
    fn the_spellable_range_is_year_0000_to_year_9999() {
        pretty_assertions::assert_eq!("0000-01-01T00:00:00Z".parse::<NgsiLdDateTime>(), Ok(NgsiLdDateTime::EARLIEST));
        pretty_assertions::assert_eq!(NgsiLdDateTime::EARLIEST.get(), utc_at(0, 1, 1));
        for text in ["0000-02-29T12:00:00Z", "2024-02-29T00:00:00Z"] {
            pretty_assertions::assert_eq!(text.parse::<NgsiLdDateTime>().map(|value| value.to_string()), Ok(text.to_owned()));
        }
        pretty_assertions::assert_eq!("9999-12-31T23:59:59.999999Z".parse::<NgsiLdDateTime>(), Ok(NgsiLdDateTime::LATEST));
        pretty_assertions::assert_eq!(NgsiLdDateTime::LATEST.to_string(), "9999-12-31T23:59:59.999999Z");
        pretty_assertions::assert_eq!(NgsiLdDateTime::LATEST.get() + TimeDelta::microseconds(1), utc_at(10_000, 1, 1));
        pretty_assertions::assert_eq!(
            NgsiLdDateTime::normalise(utc_at(0, 1, 1) - TimeDelta::microseconds(1)),
            Err(NgsiLdDateTimeError::OutOfRange)
        );
        pretty_assertions::assert_eq!(NgsiLdDateTime::normalise(utc_at(10_000, 1, 1)), Err(NgsiLdDateTimeError::OutOfRange));
        pretty_assertions::assert_eq!(
            NgsiLdDateTime::normalise(utc_at(10_000, 1, 1) - TimeDelta::nanoseconds(1)),
            Ok(NgsiLdDateTime::LATEST)
        );
    }

    #[test]
    fn a_json_string_is_read_under_the_clause_4_6_3_rules() {
        let parsed: NgsiLdDateTime = sonic_rs::from_str(r#""2026-07-25T10:00:00,5Z""#).expect("a JSON DateTime");
        pretty_assertions::assert_eq!(parsed.to_string(), "2026-07-25T10:00:00.500Z");
        for refused in [r#""2026-07-25T10:00:00+00:00""#, "12"] {
            let error = sonic_rs::from_str::<NgsiLdDateTime>(refused).expect_err("no DateTime");
            pretty_assertions::assert_eq!(error.classify(), Category::TypeUnmatched, "{refused}");
        }
    }
}
