//! A JSON value carried as data rather than interpreted.
//!
//! JSON-LD 1.1 keeps the value of a term coerced to `@json` out of expansion
//! and compaction (JSON-LD 1.1 section 4.2.2), and NGSI-LD clause 4.5.24
//! carries the `json` member of a `JsonProperty` that way: "data which is not
//! available for JSON-LD interpretation". A `GeoJSON` foreign member (IETF RFC
//! 7946 section 6.1) is the same kind of value. Such a value is held as its
//! admitted JSON text, never as a tree: it is read in place when something
//! needs to look inside it, and written out verbatim.

pub mod admission;
mod canonical_serializer;
mod canonical_sink;
mod canonical_writer;
mod captured_text;
pub mod configured_extras;
pub mod equality;
pub mod held_scalars;
pub mod json_text;
#[cfg(any(test, feature = "test-support"))]
pub mod literal_fixture;
mod literal_walk;
pub mod merge_patch;
mod named_members;
pub mod null_sentinel;
pub mod piece;
pub mod piece_walk;
pub mod processor_json;
pub mod raw_json;
mod transcription;

use crate::{
    admission::{JsonLiteralError, canonical_text},
    canonical_writer::{CanonicalWriter, copied_names::CopiedNames},
    equality::same_value,
    json_text::quoted,
    piece::JsonPiece,
    raw_json::RawJson,
    transcription::{Transcription, transcribed},
};
use andromeda_ngsi_ld_number::json_value::json_whitespace::without_surrounding_whitespace;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as DeserializeError};
use std::{borrow::Cow, fmt, str::FromStr};

/// A JSON value carried as data: a `JsonProperty` value, an `@json` literal,
/// a `GeoJSON` foreign member.
///
/// The text is admitted once: every number is spelled the canonical way
/// [`JsonNumber`](andromeda_ngsi_ld_number::JsonNumber) spells it, every
/// string and member name the way IETF RFC 8785 section 3.2.2.2 spells it, an
/// object never names a member twice, nothing nests deeper than the broker
/// admits, and members keep the order they were written in. Every route that
/// makes a literal gives one value the same text. Equality is the JSON data
/// model's: member order is ignored and numbers compare by value. A clone
/// shares the text.
#[derive(Clone, Debug)]
pub struct JsonLiteral(RawJson);

impl JsonLiteral {
    /// Admit one JSON text, its strings spelled again where the text escapes a
    /// character IETF RFC 8785 section 3.2.2.2 writes as itself.
    ///
    /// # Errors
    ///
    /// Returns [`JsonLiteralError`] when the text is not one well-formed JSON
    /// value (a lone surrogate included), names a member twice in one object,
    /// carries a number outside the supported range, or nests too deep.
    pub fn admit(text: &str) -> Result<JsonLiteral, JsonLiteralError> {
        // The canonical walk reads every token and is stricter than the JSON
        // reader's skip in what it refuses, so a text it writes is one JSON
        // value. A text it refuses is read once more, so that text that is no
        // JSON is refused for its syntax, as the reader positions it, before
        // a repeated name or a number met earlier in it.
        JsonLiteral::admit_raw(JsonPiece::new(without_surrounding_whitespace(text))).or_else(|refusal| {
            JsonPiece::read_str(text).map_err(|source| JsonLiteralError::Syntax { source })?;
            Err(refusal)
        })
    }

    /// Admit the text of one JSON value read in place.
    ///
    /// # Errors
    ///
    /// As [`JsonLiteral::admit`], for text that is one JSON value already.
    pub fn admit_raw(piece: JsonPiece<'_>) -> Result<JsonLiteral, JsonLiteralError> {
        canonical_text(piece).map(JsonLiteral::from_canonical_text)
    }

    /// Admit the value `value` serializes as. The canonical text is written
    /// once while it is checked, then scanned once for well-formedness as it
    /// is wrapped. No other text is written and nothing is parsed into a
    /// value.
    ///
    /// # Errors
    ///
    /// Returns [`JsonLiteralError`] as [`JsonLiteral::admit`] does for the
    /// text of the value, with [`JsonLiteralError::Number`] for a number no
    /// JSON number spells (a NaN, an infinity), and
    /// [`JsonLiteralError::Unwritable`] when the value's own serialization
    /// fails or it names a member with no string.
    pub fn admit_value<V: Serialize + ?Sized>(value: &V) -> Result<JsonLiteral, JsonLiteralError> {
        let mut writer = CanonicalWriter::new(CopiedNames::new());
        let written = value.serialize(&mut writer);
        writer.finish(written).and_then(JsonLiteral::from_admitted_text)
    }

    /// Hold canonical text this crate wrote with no second check: by a pass
    /// over a whole JSON value, which read every token of it, or from the
    /// pieces of admitted literals and strings it quoted itself.
    fn from_canonical_text(text: Cow<'_, str>) -> JsonLiteral {
        JsonLiteral(RawJson::trusted(text))
    }

    /// Hold text this crate wrote from admitted pieces.
    fn from_admitted_text(text: String) -> Result<JsonLiteral, JsonLiteralError> {
        RawJson::validated(text).map(JsonLiteral).map_err(|source| JsonLiteralError::Syntax { source })
    }

    /// The literal `null`.
    #[must_use]
    pub fn null() -> JsonLiteral {
        JsonLiteral(RawJson::trusted("null"))
    }

    /// The JSON string `text`.
    #[must_use]
    pub fn string(text: &str) -> JsonLiteral {
        JsonLiteral::from_canonical_text(Cow::Owned(quoted(text)))
    }

    /// The admitted JSON text.
    #[must_use]
    pub fn text(&self) -> &str {
        self.0.text()
    }

    /// The value, read in place.
    #[must_use]
    pub fn piece(&self) -> JsonPiece<'_> {
        self.0.piece()
    }

    /// The admitted text, shared.
    #[must_use]
    pub const fn raw(&self) -> &RawJson {
        &self.0
    }

    /// The admitted text, given up.
    #[must_use]
    pub fn into_raw(self) -> RawJson {
        self.0
    }
}

impl fmt::Display for JsonLiteral {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text())
    }
}

impl FromStr for JsonLiteral {
    type Err = JsonLiteralError;

    fn from_str(text: &str) -> Result<JsonLiteral, JsonLiteralError> {
        JsonLiteral::admit(text)
    }
}

// Hand-written: two literals are equal when the JSON values they spell are, so
// the comparison ignores member order and compares numbers by value; a derive
// would compare the texts.
impl PartialEq for JsonLiteral {
    fn eq(&self, other: &JsonLiteral) -> bool {
        same_value(self.piece(), other.piece())
    }
}

impl Eq for JsonLiteral {}

// Hand-written on both halves: the text is written verbatim, and read back
// from the text the JSON reader lends as written, or transcribed from whatever
// another deserializer delivers and admitted, which no derive expresses.
impl Serialize for JsonLiteral {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for JsonLiteral {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<JsonLiteral, D::Error> {
        match transcribed(deserializer)? {
            Transcription::Canonical(text) => Ok(JsonLiteral(text)),
            Transcription::Written(text) => JsonLiteral::admit(&text),
        }
        .map_err(DeserializeError::custom)
    }
}

/// The newtype name a [`JsonLiteral`] asks its deserializer for first: the
/// JSON reader answers with itself, and is then asked for the literal as
/// written; a deserializer that rewrites what it reads, as a request is read
/// through the terms its `@context` aliases, recognises the name and hands the
/// literal over as written. Every other deserializer reads the newtype as the
/// value it wraps.
pub const LITERAL_CAPTURE: &str = "$andromeda_json_literal::JsonLiteral";

#[cfg(test)]
mod tests;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: ["andromeda-configuration", "andromeda-ngsi-ld-number", "andromeda-ngsi-ld-vocabulary"],
    allow_workspace_dev_dependencies: [],
    allow_production_dependencies: [],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();

#[cfg(test)]
mod literal_golden_tests;
