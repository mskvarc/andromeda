//! A JSON number written with the very spelling it is handed.
//!
//! With `arbitrary_precision`, `serde_json` writes a number as a struct named
//! by its reserved number member whose one field, of that name, is the
//! spelling, and copies the spelling into the text unchanged. Parsing a
//! spelling into a `serde_json::Number` first would rewrite its exponent
//! (`1E-7` becomes `1e-7`, `1E3` becomes `1e+3`), so a number whose spelling
//! is already decided is handed over as that token directly, borrowed rather
//! than copied.

use crate::json_value::reader_private_members::SERDE_JSON_PRIVATE_NUMBER_MEMBER;
use serde::{Serialize, Serializer, ser::SerializeStruct};

/// A JSON number written as the spelling it borrows.
///
/// The spelling must be JSON number grammar (IETF RFC 8259 section 6): the
/// writer copies it into the text without checking it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpelledNumber<'a>(pub &'a str);

// Hand-written: the spelling is handed over as the arbitrary-precision number
// token `serde_json` writes verbatim, which no derive writes.
impl Serialize for SpelledNumber<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let SpelledNumber(spelling) = *self;
        let mut token = serializer.serialize_struct(SERDE_JSON_PRIVATE_NUMBER_MEMBER, 1)?;
        token.serialize_field(SERDE_JSON_PRIVATE_NUMBER_MEMBER, spelling)?;
        token.end()
    }
}

#[cfg(test)]
mod tests {
    use crate::spelled_number::SpelledNumber;

    #[test]
    fn a_spelling_is_written_as_the_number_it_spells_unchanged() {
        for spelling in ["0", "-0", "1.50", "1E-7", "1E3", "-2.5E-400", "15E+299", "18446744073709551616"] {
            pretty_assertions::assert_eq!(serde_json::to_string(&SpelledNumber(spelling)).ok(), Some(spelling.to_owned()));
        }
    }

    #[test]
    fn a_spelling_inside_a_document_is_written_as_a_bare_number() {
        let written = serde_json::to_string(&[SpelledNumber("1E-7"), SpelledNumber("13.4")]).ok();
        pretty_assertions::assert_eq!(written, Some("[1E-7,13.4]".to_owned()));
    }
}
