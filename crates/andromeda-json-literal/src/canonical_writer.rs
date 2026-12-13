//! Writing the canonical literal text of a value handed over piece by piece.
//!
//! A value the broker already holds (a compacted tree, a typed value, the
//! JSON-LD processor's value of an `@json` literal) is admitted as a literal by
//! writing its canonical text once, straight from what is handed over: each
//! number in the spelling [`CanonicalSpelling`] gives it (clause 4.6.3 keeps
//! the value, not the spelling), each string quoted as
//! [`quoted`](crate::json_text::quoted) spells it, the members of each object
//! in the order they are handed over. The checks text admission makes are made
//! as the text is written: a member name repeated in one object (IETF RFC 8259
//! section 4 gives it no meaning), a container nesting deeper than the broker
//! admits, and a number outside the range the broker keeps. A refusal is
//! recorded beside the writer with the path of the refused value, so it
//! survives a serialization that rewords the errors it passes on; the result
//! is the same [`JsonLiteralError`] admitting the text would give. The member
//! names of the open objects are kept as the writer's [`MemberNames`] keep
//! them: copied when each is handed over for one call alone, borrowed when
//! the value lends them for the whole writing.

mod borrowed_names;
pub(crate) mod copied_names;

use crate::{
    admission::{JsonLiteralError, StringSpelling, UnwritableValue},
    canonical_sink::CanonicalSink,
    canonical_writer::copied_names::CopiedNames,
    json_text::quoting,
    literal_walk::write_canonical,
    piece::JsonPiece,
};
use andromeda_ngsi_ld_number::{
    JsonNumberError,
    canonical_spelling::CanonicalSpelling,
    json_value::{
        JSON_NESTING_LIMIT,
        json_pointer::{JsonPointer, JsonPointerSegment},
        open_member_names::Remembered,
    },
};
use serde::ser::Error as SerializeError;
use smallvec::SmallVec;
use std::fmt::{self, Display, Write};
use thiserror::Error;
use zmij::{Buffer, Float};

/// Append the shortest decimal that reads back to the finite `value`, the
/// decimal the JSON writer writes it with.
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
                source: <sonic_rs::Error as SerializeError>::custom(refused),
            },
        }
    }
}

// Hand-written: serde requires its error trait of a serializer's error, and no
// derive provides it.
impl SerializeError for WriteError {
    fn custom<T: Display>(message: T) -> WriteError {
        WriteError::Unwritable(UnwritableValue::Serialization {
            source: <sonic_rs::Error as SerializeError>::custom(message),
        })
    }
}

/// The member names a canonical writer keeps of the objects open around the
/// value it writes, to find a name written twice in one object.
pub(crate) trait MemberNames {
    /// What is kept of the names of one open object.
    type Object;
    /// A member name as it is handed over.
    type Name;

    /// Start keeping the names of an object that opens inside the objects
    /// open so far.
    fn enter(&mut self) -> Self::Object;

    /// Keep `name` as the name of the member written next in `object`, the
    /// innermost open object, and tell whether the object named a member so
    /// before.
    fn keep(&mut self, object: &mut Self::Object, name: Self::Name) -> Remembered;

    /// The name, unescaped, of the member of `object` being written; `None`
    /// before its first member is named.
    fn current<'s>(&'s self, object: &'s Self::Object) -> Option<&'s str>;

    /// Stop keeping the names of `object`, the innermost open object, which
    /// closes.
    fn leave(&mut self, object: Self::Object);
}

/// How many open containers a writer keeps in place before it moves them to
/// the heap: a value nesting four levels deep (an object of arrays of objects
/// of arrays) is written with no allocation for the containers it opens.
const OPEN_IN_PLACE: usize = 4;

/// A container the value being written stands in.
enum Open<O> {
    /// An array, with the count of its elements already written.
    Array {
        /// The elements written before the one being written.
        written: usize,
    },
    /// An object, and what is kept of its member names.
    Object(O),
}

/// Writes the canonical text of one value, refusing what admission refuses.
pub(crate) struct CanonicalWriter<N: MemberNames> {
    /// The canonical text written so far.
    text: String,
    /// The containers the value being written stands in, outermost first.
    open: SmallVec<[Open<N::Object>; OPEN_IN_PLACE]>,
    /// The member names of the objects still open.
    names: N,
    /// The refusal that stopped the writing, once there is one.
    refusal: Option<JsonLiteralError>,
}

impl<N: MemberNames> CanonicalWriter<N> {
    /// A writer that has written nothing, keeping member names in `names`.
    pub(crate) fn new(names: N) -> CanonicalWriter<N> {
        CanonicalWriter {
            text: String::new(),
            open: SmallVec::new(),
            names,
            refusal: None,
        }
    }

    /// The canonical text the writing produced, or why there is none.
    ///
    /// # Errors
    ///
    /// Returns the recorded refusal, or [`JsonLiteralError::Unwritable`] when
    /// the value has no JSON form.
    pub(crate) fn finish(self, written: Result<(), WriteError>) -> Result<String, JsonLiteralError> {
        match (self.refusal, written) {
            (Some(refusal), Ok(()) | Err(_)) => Err(refusal),
            (None, Ok(())) => Ok(self.text),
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
        Ok(self.text.push_display(quoting(text))?)
    }

    /// Write the number `spell` writes in any JSON spelling, in its canonical
    /// spelling.
    pub(crate) fn number(&mut self, spell: impl FnOnce(&mut String) -> Result<(), WriteError>) -> Result<(), WriteError> {
        let start = self.text.len();
        spell(&mut self.text)?;
        let number = match CanonicalSpelling::of(self.text.get(start..).unwrap_or_default()) {
            Ok(CanonicalSpelling::AsWritten(_)) => return Ok(()),
            Ok(CanonicalSpelling::Rewritten(number)) => Ok(number),
            Err(source) => Err(source),
        };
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
    pub(crate) fn element(&mut self, write: impl FnOnce(&mut CanonicalWriter<N>) -> Result<(), WriteError>) -> Result<(), WriteError> {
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
        let names = self.names.enter();
        self.open.push(Open::Object(names));
        Ok(())
    }

    /// Write `name` as the name of the next member of the object open
    /// innermost; its value is written next.
    pub(crate) fn name(&mut self, name: N::Name) -> Result<(), WriteError> {
        let Some(Open::Object(object)) = self.open.last_mut() else {
            return Err(UnwritableValue::NameOutsideObject.into());
        };
        if self.names.current(object).is_some() {
            self.text.push(',');
        }
        let remembered = self.names.keep(object, name);
        self.text.push_display(quoting(self.names.current(object).unwrap_or_default()))?;
        self.text.push(':');
        match remembered {
            Remembered::New => Ok(()),
            Remembered::Repeated => Err(self.refuse(|path| JsonLiteralError::DuplicateMember { path })),
        }
    }

    /// Close the object open innermost.
    pub(crate) fn close_object(&mut self) {
        if let Some(Open::Object(object)) = self.open.pop() {
            self.names.leave(object);
        }
        self.text.push('}');
    }

    /// Write the JSON text `text` of one value handed over as written, in its
    /// canonical spelling.
    pub(crate) fn raw(&mut self, text: &str) -> Result<(), WriteError> {
        let piece = match JsonPiece::read_str(text) {
            Ok(piece) => piece,
            Err(source) => return Err(self.refuse(|_| JsonLiteralError::Syntax { source })),
        };
        let start = self.text.len();
        match write_canonical(piece, &mut self.text, self.open.len(), StringSpelling::AsWritten) {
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
        if self.open.len() >= JSON_NESTING_LIMIT {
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
            .filter_map(|open| match open {
                Open::Array { written } => Some(JsonPointerSegment::Index(*written)),
                Open::Object(object) => self.names.current(object).map(|name| JsonPointerSegment::Member(Box::from(name))),
            })
            .collect()
    }
}

impl CanonicalWriter<CopiedNames> {
    /// Write the name of the next member of the object open innermost, the
    /// name `spell` writes unescaped; its value is written next.
    pub(crate) fn spelled_name(&mut self, spell: impl FnOnce(&mut String) -> Result<(), WriteError>) -> Result<(), WriteError> {
        let name = self.names.spell(spell)?;
        self.name(name)
    }

    /// Open the object naming a variant, and write the variant's name; the
    /// variant's content is written next.
    pub(crate) fn variant(&mut self, variant: &str) -> Result<(), WriteError> {
        self.open_object()?;
        self.spelled_name(|spelled| {
            spelled.push_str(variant);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
