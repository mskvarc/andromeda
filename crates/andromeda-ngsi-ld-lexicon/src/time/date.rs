//! The NGSI-LD `Date` (ETSI GS CIM 009 v1.9.1 clause 4.6.3): a calendar date in its one spelling.
//!
//! Clause 4.6.3 writes a `Date` as `YYYY-MM-DD`, every component present. That
//! spelling is fixed-width and zero-padded, so byte-wise (`COLLATE "C"`) order
//! over the stored text is chronological order: clause 4.9's `<`, `>`, `<=` and
//! `>=` over a `Date` are answered by a plain string comparison and by the
//! B-tree index over it. A lenient spelling such as `2026-4-2` names a real day
//! but is not the clause's form and sorts nowhere near its neighbours, so it is
//! refused.

use crate::{
    parsed_text::ParsedText,
    time::{
        lexical::{self, LexicalError},
        rendering::date_text,
    },
};
use chrono::NaiveDate;
use derive_more::{AsRef, Deref, Display};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use thiserror::Error;

/// Why a text is not an NGSI-LD `Date`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NgsiLdDateError {
    /// The text is not written in the clause 4.6.3 `Date` form.
    #[error("NGSI-LD Date value {0}")]
    Lexical(#[from] LexicalError),
    /// The text is written in the form but names no calendar day.
    #[error("NGSI-LD Date value names no calendar day")]
    OutOfRange,
}

/// An NGSI-LD `Date` in its `YYYY-MM-DD` spelling.
///
/// Two values compare through [`Ord`] in chronological order, and their
/// spellings compare byte-wise in the same order. A value is only ever read
/// from its spelling, so its year has four digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, AsRef, Deref, Display, Serialize, Deserialize)]
#[serde(try_from = "ParsedText<Self>", into = "String")]
#[display("{}", date_text(*_0))]
pub struct NgsiLdDate(NaiveDate);

impl NgsiLdDate {
    /// The calendar date this value names.
    #[must_use]
    pub const fn get(self) -> NaiveDate {
        self.0
    }
}

// Validating parser: the clause 4.6.3 grammar and the calendar check are steps
// no derive expresses, and `derive_more::FromStr` would delegate to
// `NaiveDate`'s own reader, which admits unpadded components.
impl FromStr for NgsiLdDate {
    type Err = NgsiLdDateError;

    fn from_str(text: &str) -> Result<NgsiLdDate, NgsiLdDateError> {
        let date = lexical::date(text)?;
        NaiveDate::from_ymd_opt(date.year, date.month, date.day)
            .map(NgsiLdDate)
            .ok_or(NgsiLdDateError::OutOfRange)
    }
}

crate::impl_try_from_parsed_text!(NgsiLdDate);

// `derive_more::Into` would yield `Into<NaiveDate>`, the inner type. What
// `#[serde(into = "String")]` needs is the spelling, which no derive produces
// from a `chrono` value.
impl From<NgsiLdDate> for String {
    fn from(date: NgsiLdDate) -> String {
        date.to_string()
    }
}

#[cfg(test)]
mod tests {
    use crate::time::{
        date::{NgsiLdDate, NgsiLdDateError},
        lexical::LexicalError,
    };
    use proptest::prelude::*;
    use sonic_rs::error::Category;

    #[test]
    fn a_date_is_displayed_in_its_yyyy_mm_dd_spelling() {
        for row in ["2026-04-12", "0000-01-01", "0000-02-29", "2024-02-29", "9999-12-31"] {
            pretty_assertions::assert_eq!(row.parse::<NgsiLdDate>().map(|date| date.to_string()), Ok(row.to_owned()));
        }
    }

    #[test]
    fn a_day_the_calendar_does_not_have_is_out_of_range() {
        for text in ["2026-13-01", "2026-02-30", "2026-00-10", "2025-02-29"] {
            pretty_assertions::assert_eq!(text.parse::<NgsiLdDate>(), Err(NgsiLdDateError::OutOfRange), "{text}");
        }
    }

    #[test]
    fn an_unpadded_or_reduced_spelling_is_malformed() {
        for text in ["2026-4-2", "2026-04", "26-04-12", "2026-04-12T00:00:00Z", "not-a-date"] {
            pretty_assertions::assert_eq!(text.parse::<NgsiLdDate>(), Err(NgsiLdDateError::Lexical(LexicalError::Malformed)), "{text}");
        }
    }

    #[test]
    fn the_listed_dates_order_alike_by_day_and_by_byte() {
        let ordered = ["0001-01-01", "1970-01-01", "1970-01-02", "1970-02-01", "1999-12-31", "2000-01-01", "2026-04-12"];
        let parsed: Vec<NgsiLdDate> = ordered.iter().map(|value| value.parse().expect("a Date")).collect();
        for window in parsed.windows(2) {
            let (earlier, later) = (window[0], window[1]);
            assert!(earlier < later && earlier.to_string() < later.to_string(), "{earlier} before {later}");
        }
    }

    /// A date of the four-digit years, as its spelling.
    fn spelled_date() -> impl Strategy<Value = String> {
        (0_u32..=9999, 1_u32..=12, 1_u32..=28).prop_map(|(year, month, day)| format!("{year:04}-{month:02}-{day:02}"))
    }

    proptest! {
        #[test]
        fn the_byte_order_of_two_dates_is_their_chronological_order(first in spelled_date(), second in spelled_date()) {
            let (left, right) = (first.parse::<NgsiLdDate>().expect("a Date"), second.parse::<NgsiLdDate>().expect("a Date"));
            prop_assert_eq!(left < right, left.to_string() < right.to_string());
        }
    }

    #[test]
    fn a_date_is_a_json_string_in_its_yyyy_mm_dd_spelling() {
        let parsed: NgsiLdDate = sonic_rs::from_str("\"2026-08-04\"").expect("a Date");
        pretty_assertions::assert_eq!(sonic_rs::to_string(&parsed).expect("serialises"), "\"2026-08-04\"");
        for refused in ["\"2026-4-2\"", "12"] {
            let error = sonic_rs::from_str::<NgsiLdDate>(refused).expect_err("no Date");
            pretty_assertions::assert_eq!(error.classify(), Category::TypeUnmatched, "{refused}");
        }
    }
}
