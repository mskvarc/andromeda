//! The three clause 4.6.3 time value data types.
//!
//! ETSI GS CIM 009 v1.9.1 clause 4.6.3 enumerates `DateTime`, `Date` and
//! `Time` among the data types "for representing Values" and pins the string
//! form of each completely: all components present with "reduced
//! representations are not permitted", the literal `Z` designator and no other
//! zone expression, and a fraction of "one or more fractional digits, up to a
//! maximum of six".
//!
//! A value has one of those data types only when it is declared as one (annex
//! C.6): by its JSON-LD `@type`, which a user `@context` may also coerce, or
//! by the `valueType` of the Property it belongs to (clause 4.5.2). A string
//! declared as neither is a string, whatever it looks like, so it is held,
//! served and compared as the text it is. Clause 4.9 compares a target only
//! with an operand of its own data type ("if there is no equality between the
//! target value data type and the Query Term value data type ... not
//! matching"), and its `quotedStr` is a String.
//!
//! The lexical form decides in one place only: a bare `q` operand, which the
//! clause 4.9 `ComparableValue` grammar admits as a `dateTime`, a `date` or a
//! `time` by its shape ([`TimeValueForm::of`]).

use crate::time::{
    date::{NgsiLdDate, NgsiLdDateError},
    date_time::{NgsiLdDateTime, NgsiLdDateTimeError},
    instant_spelling::InstantSpelling,
    lexical_pattern::{DATE_PATTERN, DATE_TIME_PATTERN, TIME_PATTERN},
    rendering::{date_text, time_of_day_text},
    time_of_day::{NgsiLdTime, NgsiLdTimeError},
};
use andromeda_ngsi_ld_vocabulary::{compact::classes as compact_classes, expanded::classes as expanded_classes};
use derive_more::Display;
use iri_rs::Iri;
use strum::{EnumIter, IntoEnumIterator};
use thiserror::Error;

/// The width of the clause 4.6.3 `DateTime` skeleton `YYYY-MM-DDThh:mm:ss`, before its mandatory `Z`.
const DATE_TIME_SKELETON_WIDTH: usize = 19;

/// The one width of the clause 4.6.3 `Date` form `YYYY-MM-DD`.
const DATE_WIDTH: usize = 10;

/// The width of the clause 4.6.3 `Time` skeleton `hh:mm:ss`, before its mandatory `Z`.
const TIME_SKELETON_WIDTH: usize = 8;

/// Whether a character may appear anywhere in a bare clause 4.6.3 time operand.
///
/// The alphabet is wider than the conformant forms: `+` and `-` admit the
/// numeric zone offset the clause forbids, and `,` the decimal separator it
/// allows "in requests". An operand spelled with either is a time value
/// written wrongly, which is refused as malformed rather than compared as
/// text. A space, or any letter other than the `T` and `Z` designators, means
/// the operand is not an attempt at a time value at all.
const fn is_time_value_char(character: char) -> bool {
    matches!(character, '0'..='9' | '-' | ':' | '.' | ',' | '+' | 'T' | 'Z')
}

/// One of the three clause 4.6.3 time value data types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, EnumIter)]
pub enum TimeValueForm {
    /// `DateTime`, `YYYY-MM-DDThh:mm:ssZ`.
    DateTime,
    /// `Date`, `YYYY-MM-DD`.
    Date,
    /// `Time`, `hh:mm:ssZ`.
    Time,
}

impl TimeValueForm {
    /// The form a bare clause 4.9 `q` operand is written in, or `None` when it
    /// is written in none.
    ///
    /// The three forms cannot collide: the `Date` and `DateTime` forms open with
    /// a four-digit year followed by `-`, and only the longer one carries the
    /// `T` that starts a time of day, while a `Time` opens with the two hour
    /// digits followed by `:`.
    #[must_use]
    pub fn of(operand: &str) -> Option<TimeValueForm> {
        if !operand.chars().all(is_time_value_char) {
            return None;
        }
        // Every admitted character is ASCII, so a byte index is a character index.
        let bytes = operand.as_bytes();
        if bytes.len() >= DATE_TIME_SKELETON_WIDTH && bytes.get(4) == Some(&b'-') && bytes.get(10) == Some(&b'T') {
            Some(TimeValueForm::DateTime)
        } else if bytes.len() == DATE_WIDTH && bytes.get(4) == Some(&b'-') && bytes.get(7) == Some(&b'-') {
            Some(TimeValueForm::Date)
        } else if bytes.len() >= TIME_SKELETON_WIDTH && bytes.get(2) == Some(&b':') && bytes.get(5) == Some(&b':') {
            Some(TimeValueForm::Time)
        } else {
            None
        }
    }

    /// The form a datatype IRI names, or `None` when it names none of the three.
    #[must_use]
    pub fn named_by(datatype: &str) -> Option<TimeValueForm> {
        TimeValueForm::iter().find(|form| form.iri().as_str() == datatype)
    }

    /// The form a value object's `@type` declares, by the core `@context` term
    /// or by the IRI, or `None` when it declares none of the three.
    ///
    /// JSON-LD kept as its writer wrote it, such as a registration's Context
    /// Source Properties, names the datatype in either spelling.
    #[must_use]
    pub fn declared_by(datatype: &str) -> Option<TimeValueForm> {
        TimeValueForm::iter().find(|form| datatype == form.term() || datatype == form.iri().as_str())
    }

    /// The datatype IRI of this form in the NGSI-LD core vocabulary.
    #[must_use]
    pub const fn iri(self) -> Iri<&'static str> {
        match self {
            TimeValueForm::DateTime => expanded_classes::DATE_TIME,
            TimeValueForm::Date => expanded_classes::DATE,
            TimeValueForm::Time => expanded_classes::TIME,
        }
    }

    /// The core `@context` term of this form, which a compacted value object
    /// names its datatype by.
    #[must_use]
    pub const fn term(self) -> &'static str {
        match self {
            TimeValueForm::DateTime => compact_classes::DATE_TIME,
            TimeValueForm::Date => compact_classes::DATE,
            TimeValueForm::Time => compact_classes::TIME,
        }
    }

    /// The anchored regular expression the text of this form matches, the
    /// calendar check aside.
    #[must_use]
    pub const fn lexical_pattern(self) -> &'static str {
        match self {
            TimeValueForm::DateTime => DATE_TIME_PATTERN,
            TimeValueForm::Date => DATE_PATTERN,
            TimeValueForm::Time => TIME_PATTERN,
        }
    }

    /// Parse a literal as this form.
    ///
    /// # Errors
    ///
    /// Returns the clause 4.6.3 refusal of the form's own lexical type when the
    /// literal does not satisfy it.
    pub fn parse(self, literal: &str) -> Result<TimeValue, TimeValueError> {
        match self {
            TimeValueForm::DateTime => Ok(TimeValue::DateTime(literal.parse::<NgsiLdDateTime>()?)),
            TimeValueForm::Date => Ok(TimeValue::Date(literal.parse::<NgsiLdDate>()?)),
            TimeValueForm::Time => Ok(TimeValue::Time(literal.parse::<NgsiLdTime>()?)),
        }
    }
}

/// A parsed clause 4.6.3 time value.
///
/// [`Display`] renders the one spelling the broker gives each value it serves:
/// an instant and a time of day in UTC with the sub-second precision they carry
/// in groups of three digits, a date in its only spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display)]
pub enum TimeValue {
    /// A `DateTime`: an instant.
    #[display("{}", InstantSpelling::of(_0.get()))]
    DateTime(NgsiLdDateTime),
    /// A `Date`: a calendar date.
    #[display("{}", date_text(_0.get()))]
    Date(NgsiLdDate),
    /// A `Time`: a time of day in UTC.
    #[display("{}", time_of_day_text(_0.get()))]
    Time(NgsiLdTime),
}

impl TimeValue {
    /// The form this value has.
    #[must_use]
    pub const fn form(&self) -> TimeValueForm {
        match self {
            TimeValue::DateTime(_) => TimeValueForm::DateTime,
            TimeValue::Date(_) => TimeValueForm::Date,
            TimeValue::Time(_) => TimeValueForm::Time,
        }
    }
}

/// Ways a declared literal fails to be a clause 4.6.3 time value.
#[derive(Debug, Error)]
pub enum TimeValueError {
    /// The literal is declared a `DateTime` and is not one.
    #[error(transparent)]
    DateTime(#[from] NgsiLdDateTimeError),
    /// The literal is declared a `Date` and is not one.
    #[error(transparent)]
    Date(#[from] NgsiLdDateError),
    /// The literal is declared a `Time` and is not one.
    #[error(transparent)]
    Time(#[from] NgsiLdTimeError),
    /// A time datatype is declared on a JSON number or boolean; clause 4.6.3
    /// writes each of the three as a string.
    #[error("an NGSI-LD time value is a string")]
    NotAString,
}

#[cfg(test)]
mod tests {
    use crate::time::value::TimeValueForm;
    use andromeda_ngsi_ld_vocabulary::expanded::classes as expanded_classes;
    use regex::Regex;

    /// The three forms, each with its NGSI-LD class IRI and a text of its own.
    const FORMS: [(TimeValueForm, &str, &str); 3] = [
        (TimeValueForm::DateTime, "https://uri.etsi.org/ngsi-ld/DateTime", "2024-01-01T00:00:00Z"),
        (TimeValueForm::Date, "https://uri.etsi.org/ngsi-ld/Date", "2024-01-01"),
        (TimeValueForm::Time, "https://uri.etsi.org/ngsi-ld/Time", "08:00:00Z"),
    ];

    /// Each row past the first nine misses exactly one of the three shape
    /// checks of the form its other characters suggest.
    #[test]
    fn each_bare_operand_form_is_classified_by_its_shape() {
        for (operand, form) in [
            ("2024-01-01T00:00:00Z", Some(TimeValueForm::DateTime)),
            ("2024-01-01T01:00:00+01:00", Some(TimeValueForm::DateTime)),
            ("2024-01-01", Some(TimeValueForm::Date)),
            ("12:00:00.5Z", Some(TimeValueForm::Time)),
            ("13:00:00+01:00", Some(TimeValueForm::Time)),
            ("12:00:00 in the morning", None),
            ("urn:ngsi-ld:Vehicle:A4567", None),
            ("atrium", None),
            ("", None),
            ("2024-01-01Z00:00:00Z", None),
            ("2024-01:01", None),
            ("12:00-00Z", None),
            ("2024-01-01T", None),
            ("12:00:0", None),
            ("2024-1-01T00:00:00Z", None),
        ] {
            pretty_assertions::assert_eq!(TimeValueForm::of(operand), form, "{operand}");
        }
    }

    /// The core `@context` expands each form's term to the form's IRI.
    #[test]
    fn each_form_term_expands_to_its_iri() {
        for (form, iri, _) in FORMS {
            pretty_assertions::assert_eq!(form.iri().as_str(), iri);
            pretty_assertions::assert_eq!(andromeda_ngsi_ld_vocabulary::compact_to_expanded(form.term()), Some(iri));
        }
    }

    #[test]
    fn a_datatype_iri_names_its_form_and_any_other_iri_names_none() {
        for (form, iri, _) in FORMS {
            pretty_assertions::assert_eq!(TimeValueForm::named_by(iri), Some(form), "{iri}");
        }
        for iri in [expanded_classes::PROPERTY.as_str(), "http://www.w3.org/2001/XMLSchema#dateTime"] {
            pretty_assertions::assert_eq!(TimeValueForm::named_by(iri), None, "{iri}");
        }
    }

    #[test]
    fn each_form_names_the_pattern_its_own_texts_match() {
        for (form, _, own) in FORMS {
            let pattern = Regex::new(form.lexical_pattern()).expect("a regular expression");
            for (other, _, text) in FORMS {
                pretty_assertions::assert_eq!(pattern.is_match(text), other == form, "{form:?} on {text}");
            }
            assert!(pattern.is_match(own));
        }
    }

    #[test]
    fn each_form_is_declared_by_its_term_and_by_its_iri() {
        for form in [TimeValueForm::DateTime, TimeValueForm::Date, TimeValueForm::Time] {
            pretty_assertions::assert_eq!(TimeValueForm::declared_by(form.term()), Some(form));
            pretty_assertions::assert_eq!(TimeValueForm::declared_by(form.iri().as_str()), Some(form));
        }
        for datatype in ["Property", "dateTime", "http://www.w3.org/2001/XMLSchema#dateTime", ""] {
            pretty_assertions::assert_eq!(TimeValueForm::declared_by(datatype), None, "{datatype}");
        }
    }

    /// The canonical spelling of each form: no fraction, three or six digits,
    /// and `Z`; a date in its only spelling.
    #[test]
    fn each_value_displays_in_its_one_served_spelling() {
        for (form, written, served) in [
            (TimeValueForm::DateTime, "2024-01-01T00:00:00,5Z", "2024-01-01T00:00:00.500Z"),
            (TimeValueForm::DateTime, "2024-01-01T00:00:00.000Z", "2024-01-01T00:00:00Z"),
            (TimeValueForm::DateTime, "2024-01-01T00:00:00.250000Z", "2024-01-01T00:00:00.250Z"),
            (TimeValueForm::Time, "12:00:00.000Z", "12:00:00Z"),
            (TimeValueForm::Time, "12:00:00.5Z", "12:00:00.500Z"),
            (TimeValueForm::Time, "12:00:00.123456Z", "12:00:00.123456Z"),
            (TimeValueForm::Date, "2024-01-01", "2024-01-01"),
        ] {
            pretty_assertions::assert_eq!(form.parse(written).expect("a time value").to_string(), served, "{written}");
        }
    }
}
