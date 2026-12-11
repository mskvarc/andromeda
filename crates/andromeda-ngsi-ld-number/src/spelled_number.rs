//! A JSON number written with the very spelling it is handed.
//!
//! A number whose spelling is already decided (a stored number, a canonical
//! rendering) is handed to the writer as that text and copied into the output
//! unchanged, borrowed rather than copied, through the raw-number token of the
//! JSON writer. Parsing the spelling into a number first would lose it.

use crate::json_value::reader_tokens::serialize_raw_number;
use serde::{Serialize, Serializer};

/// A JSON number written as the spelling it borrows.
///
/// The spelling must be JSON number grammar (IETF RFC 8259 section 6): the
/// writer copies it into the text without checking it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpelledNumber<'a>(pub &'a str);

// Hand-written: the spelling is handed over as the raw-number token the JSON
// writer copies verbatim, which no derive writes.
impl Serialize for SpelledNumber<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let SpelledNumber(spelling) = *self;
        serialize_raw_number(spelling, serializer)
    }
}

#[cfg(test)]
mod tests {
    use crate::spelled_number::SpelledNumber;

    #[test]
    fn a_spelling_is_written_as_the_number_it_spells_unchanged() {
        for spelling in ["0", "-0", "1.50", "1E-7", "1E3", "-2.5E-400", "15E+299", "18446744073709551616"] {
            pretty_assertions::assert_eq!(sonic_rs::to_string(&SpelledNumber(spelling)).ok(), Some(spelling.to_owned()));
        }
    }

    #[test]
    fn a_spelling_inside_a_document_is_written_as_a_bare_number() {
        let written = sonic_rs::to_string(&[SpelledNumber("1E-7"), SpelledNumber("13.4")]).ok();
        pretty_assertions::assert_eq!(written, Some("[1E-7,13.4]".to_owned()));
    }

    /// A measurement whose number is written with a decided spelling.
    #[derive(serde::Serialize)]
    struct Measured<'a> {
        /// The number, as spelled.
        value: SpelledNumber<'a>,
        /// The unit, a plain string.
        unit: &'a str,
    }

    #[test]
    fn a_spelling_as_a_field_of_a_derived_struct_is_written_unchanged() {
        let written = sonic_rs::to_string(&Measured {
            value: SpelledNumber("-2.5E-400"),
            unit: "m",
        })
        .ok();
        pretty_assertions::assert_eq!(written, Some(r#"{"value":-2.5E-400,"unit":"m"}"#.to_owned()));
    }
}
