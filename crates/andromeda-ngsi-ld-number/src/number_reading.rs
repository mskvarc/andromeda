//! Reading a [`JsonNumber`] from what a deserializer delivers.
//!
//! The JSON reader lends a number as the text it is written as, so no digit is
//! lost to a double and nothing but a bare JSON number is read as one: a
//! string spelling a number is refused, as the JSON grammar keeps the two
//! apart. A deserializer that holds no JSON text (serde's buffer for a
//! flattened struct or an untagged enum, a parsed tree, a configuration file)
//! delivers the number as an integer or a double, read exactly or through the
//! double's shortest decimal.

use crate::{JsonNumber, json_value::reader_tokens::deserialize_raw_value};
use serde::{
    Deserialize,
    Deserializer,
    de::{Error as DeserializeError, Unexpected, Visitor},
};
use std::{fmt, str::FromStr};

// Hand-written: the number is read from the text it is written as, so no digit
// is lost to a double, and nothing but a bare JSON number is accepted.
impl<'de> Deserialize<'de> for JsonNumber {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<JsonNumber, D::Error> {
        deserialize_raw_value(deserializer, WrittenNumberVisitor)
    }
}

/// Reads a [`JsonNumber`] from the text a JSON reader hands over as written,
/// or from the number any other deserializer delivers.
struct WrittenNumberVisitor;

impl WrittenNumberVisitor {
    /// The number `written`, the text of one JSON value, spells.
    fn read<E: DeserializeError>(self, written: &str) -> Result<JsonNumber, E> {
        match written.as_bytes().first() {
            Some(b'-' | b'0'..=b'9') => JsonNumber::from_str(written).map_err(E::custom),
            Some(b'"') => Err(E::invalid_type(Unexpected::Other("a string"), &self)),
            Some(_) | None => Err(E::invalid_type(Unexpected::Other(written), &self)),
        }
    }
}

impl<'de> Visitor<'de> for WrittenNumberVisitor {
    type Value = JsonNumber;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON number")
    }

    fn visit_borrowed_str<E: DeserializeError>(self, written: &'de str) -> Result<JsonNumber, E> {
        self.read(written)
    }

    fn visit_str<E: DeserializeError>(self, written: &str) -> Result<JsonNumber, E> {
        self.read(written)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<JsonNumber, D::Error> {
        deserializer.deserialize_any(DeliveredNumberVisitor)
    }
}

/// Reads a [`JsonNumber`] from the number a deserializer that holds no JSON
/// text delivers: an integer exactly, a double through its shortest decimal.
struct DeliveredNumberVisitor;

impl Visitor<'_> for DeliveredNumberVisitor {
    type Value = JsonNumber;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON number")
    }

    fn visit_i64<E: DeserializeError>(self, value: i64) -> Result<JsonNumber, E> {
        Ok(JsonNumber::from(value))
    }

    fn visit_u64<E: DeserializeError>(self, value: u64) -> Result<JsonNumber, E> {
        Ok(JsonNumber::from(value))
    }

    fn visit_i128<E: DeserializeError>(self, value: i128) -> Result<JsonNumber, E> {
        Ok(JsonNumber::from(value))
    }

    fn visit_u128<E: DeserializeError>(self, value: u128) -> Result<JsonNumber, E> {
        Ok(JsonNumber::from(value))
    }

    fn visit_f64<E: DeserializeError>(self, value: f64) -> Result<JsonNumber, E> {
        JsonNumber::try_from(value).map_err(E::custom)
    }
}
