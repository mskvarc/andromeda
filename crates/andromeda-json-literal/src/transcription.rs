//! Writing the JSON value any serde deserializer delivers as JSON text.
//!
//! A literal is read from wherever serde hands it over. It first asks its
//! deserializer for the newtype [`LITERAL_CAPTURE`]: a deserializer that hands
//! a newtype's content over (the JSON reader, serde's buffer for a flattened
//! struct or a tagged enum, a parsed tree, every wrapper of one) answers with
//! itself, and is then asked for the value as written. The JSON reader lends
//! the text as written, so every number keeps its exact value, and its
//! canonical text is written as admission writes it. Any other deserializer
//! delivers values, and a deserializer that reads every newtype as the value
//! it wraps (one over a map or an array a visitor already opened, one over a
//! single string or number) delivers the value at once.
//! Delivered values are written as text while they are visited, one level at a
//! time, each member and element asked for as written again, and the text is
//! admitted afterwards like any other; no tree is built. A number delivered as
//! a double is written with the shortest decimal that reads back to it, and a
//! string or member name delivered as characters is quoted in the spelling
//! IETF RFC 8785 section 3.2.2.2 gives it, the spelling admission gives every
//! string, so a value reaches the same text by every route.

use crate::{
    LITERAL_CAPTURE,
    admission::canonical_text,
    canonical_sink::CanonicalSink,
    canonical_writer::push_shortest,
    json_text::quoting,
    piece::JsonPiece,
    raw_json::RawJson,
};
use andromeda_ngsi_ld_number::{
    JsonNumberError,
    json_value::{JSON_NESTING_LIMIT, reader_tokens::deserialize_raw_value},
};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Unexpected, Visitor};
use std::{fmt, str};
use thiserror::Error;

/// A value nesting deeper than any JSON text the broker admits.
#[derive(Debug, Error)]
#[error("a JSON literal nests deeper than the {JSON_NESTING_LIMIT} levels a JSON text may have")]
struct TooDeep;

/// The text a deserializer delivered a literal as.
pub(crate) enum Transcription {
    /// The canonical text of a value the JSON reader lent as written, already
    /// admitted.
    Canonical(RawJson),
    /// Text written from delivered values, still to be admitted.
    Written(String),
}

/// How the value a transcriber wrote reached it.
enum Reached {
    /// As written, from the JSON reader: the canonical text of the whole
    /// value when it stands at the root, held as is.
    AsWritten(Option<RawJson>),
    /// As values a deserializer delivered.
    Delivered,
}

/// Write the value `deserializer` delivers as JSON text.
///
/// # Errors
///
/// Returns the deserializer's error, or a custom one for a value JSON cannot
/// spell (bytes, a non-finite float, a map key that is not a string), a value
/// lent as written that no literal admits, or one nesting deeper than
/// [`JSON_NESTING_LIMIT`].
pub(crate) fn transcribed<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Transcription, D::Error> {
    let mut written = String::new();
    let reached = Transcriber {
        written: &mut written,
        depth: 0,
    }
    .deserialize(deserializer)?;
    Ok(match reached {
        Reached::AsWritten(Some(canonical)) => Transcription::Canonical(canonical),
        Reached::AsWritten(None) | Reached::Delivered => Transcription::Written(written),
    })
}

/// Writes one value, standing `depth` containers deep, into `written`.
struct Transcriber<'w> {
    /// The text written so far.
    written: &'w mut String,
    /// How many containers enclose the value.
    depth: usize,
}

/// Writes the value the JSON reader lends as written, or transcribes what any
/// other deserializer delivers.
struct AsWritten<'w> {
    /// The transcriber the value is written by.
    transcriber: Transcriber<'w>,
}

/// Writes the member name a deserializer delivers as a JSON string, read as
/// a `String` would be.
struct MemberName<'w> {
    /// The text written so far.
    written: &'w mut String,
}

impl Transcriber<'_> {
    /// Write the number `number` displays as.
    fn number<E: Error>(self, number: impl fmt::Display) -> Result<Reached, E> {
        self.written.push_display(number).map_err(E::custom)?;
        Ok(Reached::Delivered)
    }

    /// The transcriber for a value one level deeper.
    ///
    /// # Errors
    ///
    /// Refuses a container standing at the deepest level a JSON text may have.
    fn nested<E: Error>(&mut self) -> Result<Transcriber<'_>, E> {
        if self.depth >= JSON_NESTING_LIMIT {
            return Err(E::custom(TooDeep));
        }
        Ok(Transcriber {
            written: self.written,
            depth: self.depth + 1,
        })
    }
}

impl<'de> DeserializeSeed<'de> for Transcriber<'_> {
    type Value = Reached;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Reached, D::Error> {
        deserializer.deserialize_newtype_struct(LITERAL_CAPTURE, self)
    }
}

impl<'de> Visitor<'de> for AsWritten<'_> {
    type Value = Reached;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value as written")
    }

    fn visit_str<E: Error>(self, written: &str) -> Result<Reached, E> {
        let canonical = canonical_text(JsonPiece::new(written)).map_err(E::custom)?;
        let Transcriber { written: text, depth } = self.transcriber;
        if depth == 0 && text.is_empty() {
            return Ok(Reached::AsWritten(Some(RawJson::trusted(canonical))));
        }
        text.push_str(&canonical);
        Ok(Reached::AsWritten(None))
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<Reached, D::Error> {
        deserializer.deserialize_any(self.transcriber).map(|_| Reached::Delivered)
    }
}

impl<'de> Visitor<'de> for Transcriber<'_> {
    type Value = Reached;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E: Error>(self, flag: bool) -> Result<Reached, E> {
        self.written.push_str(if flag { "true" } else { "false" });
        Ok(Reached::Delivered)
    }

    fn visit_i64<E: Error>(self, number: i64) -> Result<Reached, E> {
        self.number(number)
    }

    fn visit_u64<E: Error>(self, number: u64) -> Result<Reached, E> {
        self.number(number)
    }

    fn visit_i128<E: Error>(self, number: i128) -> Result<Reached, E> {
        self.number(number)
    }

    fn visit_u128<E: Error>(self, number: u128) -> Result<Reached, E> {
        self.number(number)
    }

    fn visit_f64<E: Error>(self, number: f64) -> Result<Reached, E> {
        if !number.is_finite() {
            return Err(E::custom(JsonNumberError::NotFinite { value: number }));
        }
        push_shortest(self.written, number);
        Ok(Reached::Delivered)
    }

    fn visit_str<E: Error>(self, text: &str) -> Result<Reached, E> {
        self.written.push_display(quoting(text)).map_err(E::custom)?;
        Ok(Reached::Delivered)
    }

    fn visit_unit<E: Error>(self) -> Result<Reached, E> {
        self.written.push_str("null");
        Ok(Reached::Delivered)
    }

    fn visit_none<E: Error>(self) -> Result<Reached, E> {
        self.visit_unit()
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Reached, D::Error> {
        self.deserialize(deserializer)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<Reached, D::Error> {
        deserialize_raw_value(deserializer, AsWritten { transcriber: self })
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<Reached, A::Error> {
        let nested = self.nested()?;
        nested.written.push('[');
        let mut first = true;
        loop {
            // The separator is written before the element is known to exist,
            // and taken back when the array turns out to have ended.
            let mark = nested.written.len();
            if !first {
                nested.written.push(',');
            }
            let element = Transcriber {
                written: nested.written,
                depth: nested.depth,
            };
            if seq.next_element_seed(element)?.is_none() {
                nested.written.truncate(mark);
                break;
            }
            first = false;
        }
        nested.written.push(']');
        Ok(Reached::Delivered)
    }

    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Reached, A::Error> {
        self.written.push('{');
        if map.next_key_seed(MemberName { written: self.written })?.is_none() {
            self.written.push('}');
            return Ok(Reached::Delivered);
        }
        let nested = self.nested()?;
        loop {
            nested.written.push(':');
            map.next_value_seed(Transcriber {
                written: nested.written,
                depth: nested.depth,
            })?;
            // The separator is written before the next member is known to
            // exist, and taken back when the object turns out to have ended.
            let mark = nested.written.len();
            nested.written.push(',');
            if map.next_key_seed(MemberName { written: nested.written })?.is_none() {
                nested.written.truncate(mark);
                break;
            }
        }
        nested.written.push('}');
        Ok(Reached::Delivered)
    }
}

impl<'de> DeserializeSeed<'de> for MemberName<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_string(self)
    }
}

impl Visitor<'_> for MemberName<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a string")
    }

    fn visit_str<E: Error>(self, name: &str) -> Result<(), E> {
        self.written.push_display(quoting(name)).map_err(E::custom)
    }

    fn visit_bytes<E: Error>(self, name: &[u8]) -> Result<(), E> {
        let text = str::from_utf8(name).map_err(|_| E::invalid_value(Unexpected::Bytes(name), &self))?;
        self.visit_str(text)
    }
}
