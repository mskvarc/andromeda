//! Admitting one JSON text as a literal.
//!
//! Admission rewrites the text in one pass over its tokens
//! ([`literal_walk`](crate::literal_walk)): whitespace goes, each number takes
//! the canonical spelling
//! [`JsonNumber`](andromeda_ngsi_ld_number::JsonNumber) gives it (clause 4.6.3 keeps the mathematical value, not
//! the spelling), each string and member name takes the one spelling IETF RFC
//! 8785 section 3.2.2.2 gives it, each object keeps its members in written
//! order, and an object naming a member twice is refused, because IETF RFC
//! 8259 section 4 leaves the meaning of a repeated name undefined and a
//! literal could not give it back. In that spelling only the quotation mark,
//! the reverse solidus and the control characters are escaped, each in its
//! short form where JSON has one and as a lowercase `\u00xx` otherwise, and
//! every other character is written as itself; a string written without an
//! escape is in it already. A lone surrogate is no character, and the text
//! holding one is refused for its syntax.

use crate::{canonical_sink::RewrittenText, literal_walk::write_canonical, piece::JsonPiece};
use andromeda_ngsi_ld_number::{
    JsonNumberError,
    json_value::{
        JSON_NESTING_LIMIT,
        json_error_text::JsonErrorText,
        json_pointer::{JsonPointer, JsonPointerSegment},
    },
};
use jstrict::parse::Error as ProcessorParseError;
use std::{borrow::Cow, fmt::Error as FormatError};
use thiserror::Error;

/// Why a JSON text is not admitted as a literal.
#[derive(Debug, Error)]
pub enum JsonLiteralError {
    /// The text is not one well-formed JSON value.
    #[error("the text is not one well-formed JSON value: {}", JsonErrorText::new(.source))]
    Syntax {
        /// The JSON grammar error.
        source: sonic_rs::Error,
    },
    /// An object names one member twice.
    #[error("the member at {path} is named twice in its object, and IETF RFC 8259 gives a repeated member name no meaning")]
    DuplicateMember {
        /// Where the repeated member stands.
        path: JsonPointer,
    },
    /// A number is not one the broker keeps exactly.
    #[error("the JSON number at {path} is refused: {source}")]
    Number {
        /// Where the number stands.
        path: JsonPointer,
        /// The exact-number syntax or supported-range failure.
        source: JsonNumberError,
    },
    /// The value nests deeper than any JSON text the broker admits.
    #[error("the value at {path} nests deeper than the {JSON_NESTING_LIMIT} levels a JSON text may have")]
    TooDeep {
        /// The value one level too deep.
        path: JsonPointer,
    },
    /// The literal could not be handed to the JSON-LD processor.
    #[error("the literal could not be read as JSON-LD processor input: {source}")]
    ProcessorText {
        /// The processor's JSON grammar error.
        source: ProcessorParseError,
    },
    /// A value handed over for writing has no JSON form.
    #[error("the value has no JSON form: {source}")]
    Unwritable {
        /// Why the value has none.
        source: UnwritableValue,
    },
}

/// Why a value handed over for writing has no JSON form.
#[derive(Debug, Error)]
pub enum UnwritableValue {
    /// The value's own serialization failed.
    #[error("its serialization failed: {}", JsonErrorText::new(.source))]
    Serialization {
        /// The failure, as the serialization reported it.
        source: sonic_rs::Error,
    },
    /// A member is named by a value that is no string (IETF RFC 8259 section
    /// 4 names a member by a string).
    #[error("a member is named by a value that is no string")]
    NameNotString,
    /// A member is named by a floating-point number no JSON number spells.
    #[error("a member is named by a number no JSON number spells")]
    NameNotFinite,
    /// A member name was handed over outside an object.
    #[error("a member name was handed over outside an object")]
    NameOutsideObject,
    /// The text could not be written.
    #[error("its text could not be written: {source}")]
    Text {
        /// The formatter's failure.
        source: FormatError,
    },
}

/// What admission refused, before its location is known.
pub(crate) enum Refusal {
    /// The text is not one well-formed JSON value.
    Syntax(sonic_rs::Error),
    /// An object names one member twice.
    DuplicateMember,
    /// A number is not one the broker keeps exactly.
    Number(JsonNumberError),
    /// The value nests too deep.
    TooDeep,
    /// The canonical text could not be written.
    Text(FormatError),
}

/// A refusal and the path to it, collected leaf first as the walk unwinds.
pub(crate) struct Located {
    /// What was refused.
    refusal: Refusal,
    /// The path from the refused value back up to the root.
    reversed: Vec<JsonPointerSegment>,
}

impl Located {
    /// A refusal at the value `path` leads to from the piece written, root
    /// first.
    pub(crate) fn at(refusal: Refusal, mut path: Vec<JsonPointerSegment>) -> Located {
        path.reverse();
        Located { refusal, reversed: path }
    }

    /// The refusal of a value written at `enclosing`, the path from the root
    /// of the document to the value, root first.
    pub(crate) fn below(mut self, enclosing: Vec<JsonPointerSegment>) -> JsonLiteralError {
        self.reversed.extend(enclosing.into_iter().rev());
        JsonLiteralError::from(self)
    }
}

impl From<Located> for JsonLiteralError {
    fn from(located: Located) -> JsonLiteralError {
        let path = JsonPointer::from_segments(located.reversed.into_iter().rev().collect());
        match located.refusal {
            Refusal::Syntax(source) => JsonLiteralError::Syntax { source },
            Refusal::DuplicateMember => JsonLiteralError::DuplicateMember { path },
            Refusal::Number(source) => JsonLiteralError::Number { path, source },
            Refusal::TooDeep => JsonLiteralError::TooDeep { path },
            Refusal::Text(source) => JsonLiteralError::Unwritable {
                source: UnwritableValue::Text { source },
            },
        }
    }
}

/// The canonical text of one JSON value read in place, a slice of the text
/// read when it is that text already.
///
/// # Errors
///
/// Returns [`JsonLiteralError`] for a repeated member name, a number outside
/// the supported range, or nesting deeper than [`JSON_NESTING_LIMIT`].
pub(crate) fn canonical_text(piece: JsonPiece<'_>) -> Result<Cow<'_, str>, JsonLiteralError> {
    let mut written = RewrittenText::new(piece.text());
    write_canonical(piece, &mut written, 0)?;
    Ok(written.into_text())
}
