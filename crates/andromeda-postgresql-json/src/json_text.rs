//! The JSON text of a `json` or `jsonb` column, borrowed straight from the row,
//! and the text a typed value is bound as to reach such a column.
//!
//! A stored entity document, a durable queue job or a temporal intent is read
//! by a typed streaming decoder over the column's bytes. Decoding the column
//! into a JSON tree first would build and walk a whole tree per row only to
//! hand it to that decoder, so the column is read as its text and nothing
//! else.
//!
//! A `json` column keeps the text it is handed. A `jsonb` parameter is parsed
//! by the server into its binary form and printed again before a `json` column
//! stores it, so a value meant for a `json` column is bound as the text its own
//! `Serialize` writes and its statement casts that text `::json`.

use crate::column_type::{JSONB, holds_json};
use serde::Serialize;
use sqlx::{
    Decode,
    Postgres,
    Type,
    ValueRef,
    error::BoxDynError,
    postgres::{PgTypeInfo, PgValueFormat, PgValueRef},
};
use std::str;
use thiserror::Error;

/// The version byte that opens every binary `jsonb` value. `PostgreSQL` has
/// defined only version 1 of that layout.
pub(crate) const JSONB_VERSION: u8 = 0x01;

/// The JSON text of one `json` or `jsonb` column value, borrowed from the row
/// it was read from.
///
/// The text is checked to be UTF-8 once, as it is read, so a decoder reads it
/// as `&str` without checking it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonText<'r>(&'r str);

impl<'r> JsonText<'r> {
    /// View JSON text already held in memory as a column value would be read.
    #[must_use]
    pub const fn new(text: &'r str) -> JsonText<'r> {
        JsonText(text)
    }

    /// The JSON text, without the binary `jsonb` format's version byte.
    #[must_use]
    pub const fn as_str(self) -> &'r str {
        self.0
    }

    /// The UTF-8 bytes of the JSON text.
    #[must_use]
    pub const fn as_bytes(self) -> &'r [u8] {
        self.0.as_bytes()
    }
}

/// Why a binary `jsonb` value carries no JSON text this reader understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum JsonTextError {
    /// The value carries no version byte at all.
    #[error("a binary jsonb value is empty")]
    Empty,
    /// The value opens with a format version `PostgreSQL` has not defined.
    #[error("a binary jsonb value has format version {0}, not 1")]
    Version(u8),
}

/// The JSON text a typed value is bound as, for a column its statement casts
/// `::json`; `None` where there is no value.
///
/// # Errors
///
/// Returns the serializer's error when the value cannot be written as JSON.
pub fn optional_json_text<T: Serialize + ?Sized>(value: Option<&T>) -> Result<Option<String>, sonic_rs::Error> {
    value.map(sonic_rs::to_string).transpose()
}

/// The JSON text of a column value read in `format` from a column of type
/// `ty`: a binary `jsonb` value opens with its version byte, while every text
/// value and every `json` value is the text itself.
pub(crate) fn column_text<'r>(bytes: &'r [u8], format: PgValueFormat, ty: &PgTypeInfo) -> Result<&'r [u8], JsonTextError> {
    if format != PgValueFormat::Binary || *ty != JSONB {
        return Ok(bytes);
    }
    match bytes.split_first() {
        Some((&JSONB_VERSION, text)) => Ok(text),
        Some((version, _)) => Err(JsonTextError::Version(*version)),
        None => Err(JsonTextError::Empty),
    }
}

// Hand-written because no derive maps a column type onto a borrowed byte view:
// the declared type is `jsonb`, and a `json` column is accepted as well.
impl Type<Postgres> for JsonText<'_> {
    fn type_info() -> PgTypeInfo {
        JSONB
    }

    fn compatible(ty: &PgTypeInfo) -> bool {
        holds_json(ty)
    }
}

// Hand-written for the same reason: the decode is a view over the row's bytes
// with the binary `jsonb` format's version byte stripped, which no derive
// expresses.
impl<'r> Decode<'r, Postgres> for JsonText<'r> {
    fn decode(value: PgValueRef<'r>) -> Result<JsonText<'r>, BoxDynError> {
        let text = column_text(value.as_bytes()?, value.format(), &value.type_info())?;
        Ok(JsonText(str::from_utf8(text)?))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        column_type::{JSON, JSONB},
        json_text::{JsonText, JsonTextError, column_text, optional_json_text},
    };
    use pretty_assertions::assert_eq;
    use sqlx::{Postgres, Type, postgres::PgValueFormat};

    #[test]
    fn the_text_view_accepts_json_and_jsonb_columns() {
        assert_eq!(<JsonText<'_> as Type<Postgres>>::type_info(), JSONB);
        assert!(<JsonText<'_> as Type<Postgres>>::compatible(&JSONB));
        assert!(<JsonText<'_> as Type<Postgres>>::compatible(&JSON));
        assert!(!<JsonText<'_> as Type<Postgres>>::compatible(&<String as Type<Postgres>>::type_info()));
    }

    #[test]
    fn the_text_view_hands_back_the_text_it_borrows() {
        let text = r#"[{"@id":"urn:ngsi-ld:A"}]"#;
        assert_eq!(JsonText(text).as_str(), text);
        assert_eq!(JsonText(text).as_bytes(), text.as_bytes());
    }

    #[test]
    fn an_unknown_format_version_names_the_version_it_found() {
        assert_eq!(JsonTextError::Version(2).to_string(), "a binary jsonb value has format version 2, not 1");
    }

    /// `json_send` writes a `json` value's text as it is, with no version byte,
    /// so a leading byte is never stripped from it.
    #[test]
    fn a_json_column_hands_back_its_text_unchanged() {
        let text = br#"{"a":1}"#;
        let read = column_text(text, PgValueFormat::Binary, &JSON);
        assert_eq!(read, Ok(&text[..]));
    }

    #[test]
    fn a_binary_jsonb_value_loses_only_its_version_byte() {
        let read = column_text(b"\x01{\"a\":1}", PgValueFormat::Binary, &JSONB);
        assert_eq!(read, Ok(&br#"{"a":1}"#[..]));
    }

    #[test]
    fn a_text_jsonb_value_is_its_text() {
        let read = column_text(br#"{"a": 1}"#, PgValueFormat::Text, &JSONB);
        assert_eq!(read, Ok(&br#"{"a": 1}"#[..]));
    }

    #[test]
    fn a_binary_jsonb_value_of_another_version_or_none_is_refused() {
        assert_eq!(column_text(b"\x02{}", PgValueFormat::Binary, &JSONB), Err(JsonTextError::Version(2)));
        assert_eq!(column_text(b"", PgValueFormat::Binary, &JSONB), Err(JsonTextError::Empty));
    }

    #[test]
    fn a_value_is_bound_as_the_text_its_serializer_writes() {
        assert_eq!(optional_json_text(Some(&[1, 2])).expect("serialises"), Some("[1,2]".to_owned()));
        assert_eq!(optional_json_text::<[u8]>(None).expect("nothing to serialise"), None);
    }
}
