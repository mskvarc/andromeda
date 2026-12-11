//! Writing the JSON value any serde deserializer delivers as JSON text.
//!
//! A literal is read from wherever serde hands it over. It first asks its
//! deserializer for the newtype [`LITERAL_CAPTURE`]: a deserializer that hands
//! a newtype's content over (the JSON reader, serde's buffer for a flattened
//! struct or a tagged enum, a parsed tree, every wrapper of one) answers with
//! itself, and is then asked for the value as written. The JSON reader lends
//! the text as written, so every number keeps its exact value; its canonical
//! text is written with every string written again from its characters. Any
//! other deserializer delivers values, and a deserializer that reads every
//! newtype as the value it wraps (one over a map or an array a visitor already
//! opened, one over a single string or number) delivers the value at once.
//! Delivered values are written as text while they are visited, one level at a
//! time, each member and element asked for as written again, and the text is
//! admitted afterwards like any other; no tree is built. A number delivered as
//! a double is written with the shortest decimal that reads back to it.

use crate::{
    LITERAL_CAPTURE,
    admission::{StringSpelling, canonical_text},
    piece::JsonPiece,
    raw_json::RawJson,
};
use andromeda_ngsi_ld_number::{
    JsonNumberError,
    json_value::{JSON_NESTING_LIMIT, reader_tokens::deserialize_raw_value},
};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use std::fmt;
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

impl Transcriber<'_> {
    /// Write `text` as a JSON string.
    fn string<E: Error>(&mut self, text: &str) -> Result<(), E> {
        let quoted = sonic_rs::to_string(text).map_err(E::custom)?;
        self.written.push_str(&quoted);
        Ok(())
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
        let canonical = canonical_text(JsonPiece::new(written), StringSpelling::Rewritten).map_err(E::custom)?;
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
        self.written.push_str(&number.to_string());
        Ok(Reached::Delivered)
    }

    fn visit_u64<E: Error>(self, number: u64) -> Result<Reached, E> {
        self.written.push_str(&number.to_string());
        Ok(Reached::Delivered)
    }

    fn visit_i128<E: Error>(self, number: i128) -> Result<Reached, E> {
        self.written.push_str(&number.to_string());
        Ok(Reached::Delivered)
    }

    fn visit_u128<E: Error>(self, number: u128) -> Result<Reached, E> {
        self.written.push_str(&number.to_string());
        Ok(Reached::Delivered)
    }

    fn visit_f64<E: Error>(self, number: f64) -> Result<Reached, E> {
        if !number.is_finite() {
            return Err(E::custom(JsonNumberError::NotFinite { value: number }));
        }
        let written = sonic_rs::to_string(&number).map_err(E::custom)?;
        self.written.push_str(&written);
        Ok(Reached::Delivered)
    }

    fn visit_str<E: Error>(mut self, text: &str) -> Result<Reached, E> {
        self.string(text)?;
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
        let Some(first_name) = map.next_key::<String>()? else {
            self.written.push_str("{}");
            return Ok(Reached::Delivered);
        };
        let mut nested = self.nested()?;
        nested.written.push('{');
        let mut name = Some(first_name);
        while let Some(current) = name {
            nested.string(&current)?;
            nested.written.push(':');
            map.next_value_seed(Transcriber {
                written: nested.written,
                depth: nested.depth,
            })?;
            name = map.next_key::<String>()?;
            if name.is_some() {
                nested.written.push(',');
            }
        }
        nested.written.push('}');
        Ok(Reached::Delivered)
    }
}
