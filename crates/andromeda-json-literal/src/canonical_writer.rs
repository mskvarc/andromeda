//! Writing the canonical literal text of a value that serializes itself.
//!
//! A value the broker already holds (a compacted tree, a typed value) is
//! admitted as a literal by writing its canonical text once, straight from
//! what its serialization hands over: each number in the spelling
//! [`JsonNumber`] gives it (clause 4.6.3 keeps the value, not the spelling),
//! each string quoted as [`quoted`](crate::json_text::quoted) spells it, the
//! members of each object in the order they are handed over. The checks text
//! admission makes are made as the text is written: a member name repeated in
//! one object (IETF RFC 8259 section 4 gives it no meaning), a container
//! nesting deeper than the reader accepts, and a number outside the range the
//! broker keeps. A refusal is recorded beside the writer with the path of the
//! refused value, so it survives a serialization that rewords the errors it
//! passes on; the result is the same [`JsonLiteralError`] admitting the text
//! would give.

use crate::{
    JsonLiteral,
    admission::{JsonLiteralError, UnwritableValue, write_canonical},
    json_text::push_quoted,
    piece::JsonPiece,
};
use andromeda_ngsi_ld_number::{
    JsonNumber,
    JsonNumberError,
    json_value::{
        READER_NESTING_LIMIT,
        json_pointer::{JsonPointer, JsonPointerSegment},
    },
};
use serde::ser::Error as SerializeError;
use serde_json::{Error as JsonError, value::RawValue};
use std::{
    fmt::{self, Display, Write},
    ops::Range,
    str::FromStr,
};
use thiserror::Error;
use zmij::{Buffer, Float};

/// Append the shortest decimal that reads back to the finite `value`, the
/// decimal `serde_json` writes it with.
pub(crate) fn push_shortest<F: Float>(text: &mut String, value: F) {
    text.push_str(Buffer::new().format_finite(value));
}

/// Why the writing of a value stopped.
#[derive(Debug, Error)]
pub(crate) enum WriteError {
    /// The value is refused as a literal; the refusal is recorded beside the
    /// writer.
    #[error("the value is refused as a JSON literal")]
    Refused,
    /// The value has no JSON form.
    #[error(transparent)]
    Unwritable(#[from] UnwritableValue),
    /// Appending to the text failed, which appending to a `String` never does.
    #[error("the literal text could not be written")]
    Format(#[from] fmt::Error),
}

impl WriteError {
    /// Why the value has no JSON form, the writing having stopped at `self`
    /// with no refusal recorded.
    fn into_unwritable(self) -> UnwritableValue {
        match self {
            WriteError::Unwritable(unwritable) => unwritable,
            WriteError::Format(source) => UnwritableValue::Text { source },
            refused @ WriteError::Refused => UnwritableValue::Serialization {
                source: <JsonError as SerializeError>::custom(refused),
            },
        }
    }
}

// Hand-written: serde requires its error trait of a serializer's error, and no
// derive provides it.
impl SerializeError for WriteError {
    fn custom<T: Display>(message: T) -> WriteError {
        WriteError::Unwritable(UnwritableValue::Serialization {
            source: <JsonError as SerializeError>::custom(message),
        })
    }
}

/// A container the value being written stands in.
enum Open {
    /// An array, with the count of its elements already written.
    Array {
        /// The elements written before the one being written.
        written: usize,
    },
    /// An object.
    Object {
        /// The index in [`CanonicalWriter::names`] of the object's first
        /// member name.
        first: usize,
        /// Whether every name was greater than the one before it, which makes
        /// a repetition impossible without comparing a new name to more than
        /// the last.
        ascending: bool,
    },
}

/// Writes the canonical text of one value, refusing what admission refuses.
pub(crate) struct CanonicalWriter {
    /// The canonical text written so far.
    text: String,
    /// The containers the value being written stands in, outermost first.
    open: Vec<Open>,
    /// The member names, unescaped, of the objects still open, each object's
    /// names after those of the object enclosing it.
    spelled: String,
    /// Where each name of [`CanonicalWriter::spelled`] stands in it.
    names: Vec<Range<usize>>,
    /// The refusal that stopped the writing, once there is one.
    refusal: Option<JsonLiteralError>,
}

impl CanonicalWriter {
    /// A writer that has written nothing.
    pub(crate) const fn new() -> CanonicalWriter {
        CanonicalWriter {
            text: String::new(),
            open: Vec::new(),
            spelled: String::new(),
            names: Vec::new(),
            refusal: None,
        }
    }

    /// The literal the writing produced, or why there is none.
    ///
    /// The text is held through `serde_json`'s raw-value constructor, which
    /// checks it once for well-formedness without allocating; handing it over
    /// unchecked through the serializer copies it into a buffer of its own,
    /// which costs more than the check for the short values most literals are.
    ///
    /// # Errors
    ///
    /// Returns the recorded refusal, or [`JsonLiteralError::Unwritable`] when
    /// the value has no JSON form.
    pub(crate) fn finish(self, written: Result<(), WriteError>) -> Result<JsonLiteral, JsonLiteralError> {
        match (self.refusal, written) {
            (Some(refusal), Ok(()) | Err(_)) => Err(refusal),
            (None, Ok(())) => JsonLiteral::from_admitted_text(self.text),
            (None, Err(error)) => Err(JsonLiteralError::Unwritable {
                source: error.into_unwritable(),
            }),
        }
    }

    /// Write `null`.
    pub(crate) fn null(&mut self) {
        self.text.push_str("null");
    }

    /// Write `true` or `false`.
    pub(crate) fn boolean(&mut self, flag: bool) {
        self.text.push_str(if flag { "true" } else { "false" });
    }

    /// Write `text` as a JSON string.
    pub(crate) fn string(&mut self, text: &str) -> Result<(), WriteError> {
        Ok(push_quoted(&mut self.text, text)?)
    }

    /// Write the number `spell` writes in any JSON spelling, in its canonical
    /// spelling.
    pub(crate) fn number(&mut self, spell: impl FnOnce(&mut String) -> Result<(), WriteError>) -> Result<(), WriteError> {
        let start = self.text.len();
        spell(&mut self.text)?;
        let spelling = self.text.get(start..).unwrap_or_default();
        if JsonNumber::is_canonical_spelling(spelling) {
            return Ok(());
        }
        let number = JsonNumber::from_str(spelling);
        self.text.truncate(start);
        match number {
            Ok(number) => Ok(write!(self.text, "{number}")?),
            Err(source) => Err(self.refuse(|path| JsonLiteralError::Number { path, source })),
        }
    }

    /// Write the integer `number`.
    pub(crate) fn integer(&mut self, number: impl Display) -> Result<(), WriteError> {
        self.number(|text| Ok(write!(text, "{number}")?))
    }

    /// Write the floating-point number `value`, `as_double` being the same
    /// number as a double, in the spelling of the shortest decimal that reads
    /// back to it.
    pub(crate) fn float<F: Float>(&mut self, value: F, as_double: f64) -> Result<(), WriteError> {
        if !as_double.is_finite() {
            let source = JsonNumberError::NotFinite { value: as_double };
            return Err(self.refuse(|path| JsonLiteralError::Number { path, source }));
        }
        self.number(|text| {
            push_shortest(text, value);
            Ok(())
        })
    }

    /// Open an array.
    pub(crate) fn open_array(&mut self) -> Result<(), WriteError> {
        self.nest()?;
        self.text.push('[');
        self.open.push(Open::Array { written: 0 });
        Ok(())
    }

    /// Write one element of the array open innermost by `write`.
    pub(crate) fn element(&mut self, write: impl FnOnce(&mut CanonicalWriter) -> Result<(), WriteError>) -> Result<(), WriteError> {
        if let Some(Open::Array { written }) = self.open.last()
            && *written > 0
        {
            self.text.push(',');
        }
        write(self)?;
        if let Some(Open::Array { written }) = self.open.last_mut() {
            *written += 1;
        }
        Ok(())
    }

    /// Close the array open innermost.
    pub(crate) fn close_array(&mut self) {
        self.open.pop();
        self.text.push(']');
    }

    /// Open an object.
    pub(crate) fn open_object(&mut self) -> Result<(), WriteError> {
        self.nest()?;
        self.text.push('{');
        self.open.push(Open::Object {
            first: self.names.len(),
            ascending: true,
        });
        Ok(())
    }

    /// Write the name of the next member of the object open innermost, the
    /// name `spell` writes unescaped; its value is written next.
    pub(crate) fn name(&mut self, spell: impl FnOnce(&mut String) -> Result<(), WriteError>) -> Result<(), WriteError> {
        let start = self.spelled.len();
        spell(&mut self.spelled)?;
        let name = start..self.spelled.len();
        let Some(Open::Object { first, ascending }) = self.open.last_mut() else {
            return Err(UnwritableValue::NameOutsideObject.into());
        };
        let (first, earlier) = (*first, self.names.get(*first..).unwrap_or_default());
        let spelling = self.spelled.get(name.clone()).unwrap_or_default();
        let after_last = earlier
            .last()
            .and_then(|last| self.spelled.get(last.clone()))
            .is_none_or(|last| last < spelling);
        let repeated = !(*ascending && after_last) && earlier.iter().any(|other| self.spelled.get(other.clone()) == Some(spelling));
        *ascending &= after_last;
        if self.names.len() > first {
            self.text.push(',');
        }
        push_quoted(&mut self.text, spelling)?;
        self.text.push(':');
        self.names.push(name);
        if repeated {
            return Err(self.refuse(|path| JsonLiteralError::DuplicateMember { path }));
        }
        Ok(())
    }

    /// Open the object naming a variant, and write the variant's name; the
    /// variant's content is written next.
    pub(crate) fn variant(&mut self, variant: &str) -> Result<(), WriteError> {
        self.open_object()?;
        self.name(|spelled| {
            spelled.push_str(variant);
            Ok(())
        })
    }

    /// Close the object open innermost.
    pub(crate) fn close_object(&mut self) {
        if let Some(Open::Object { first, .. }) = self.open.pop() {
            if let Some(name) = self.names.get(first) {
                self.spelled.truncate(name.start);
            }
            self.names.truncate(first);
        }
        self.text.push('}');
    }

    /// Write the JSON text `text` of one value handed over as written, in its
    /// canonical spelling.
    pub(crate) fn raw(&mut self, text: &str) -> Result<(), WriteError> {
        let raw = match serde_json::from_str::<&RawValue>(text) {
            Ok(raw) => raw,
            Err(source) => return Err(self.refuse(|_| JsonLiteralError::Syntax { source })),
        };
        let start = self.text.len();
        match write_canonical(JsonPiece::new(raw), &mut self.text, self.open.len()) {
            Ok(()) => Ok(()),
            Err(located) => {
                self.text.truncate(start);
                let refusal = located.below(self.path());
                self.refusal.get_or_insert(refusal);
                Err(WriteError::Refused)
            }
        }
    }

    /// Refuse a container opened at the deepest level a JSON text may have.
    fn nest(&mut self) -> Result<(), WriteError> {
        if self.open.len() >= READER_NESTING_LIMIT {
            return Err(self.refuse(|path| JsonLiteralError::TooDeep { path }));
        }
        Ok(())
    }

    /// Record the refusal `refusal` makes of the path to the value being
    /// written, unless an earlier refusal is recorded.
    fn refuse(&mut self, refusal: impl FnOnce(JsonPointer) -> JsonLiteralError) -> WriteError {
        if self.refusal.is_none() {
            self.refusal = Some(refusal(JsonPointer::from_segments(self.path())));
        }
        WriteError::Refused
    }

    /// The path from the root to the value being written.
    fn path(&self) -> Vec<JsonPointerSegment> {
        self.open
            .iter()
            .enumerate()
            .filter_map(|(depth, open)| match open {
                Open::Array { written } => Some(JsonPointerSegment::Index(*written)),
                Open::Object { first, .. } => {
                    let next_first = self.open.get(depth + 1..).and_then(|deeper| {
                        deeper.iter().find_map(|open| match open {
                            Open::Object { first, .. } => Some(*first),
                            Open::Array { .. } => None,
                        })
                    });
                    let current = next_first.unwrap_or(self.names.len()).checked_sub(1).filter(|current| current >= first)?;
                    let name = self.names.get(current).and_then(|name| self.spelled.get(name.clone()))?;
                    Some(JsonPointerSegment::Member(Box::from(name)))
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
