//! A typed value bound to a `jsonb` parameter, or read from a `json` or
//! `jsonb` column, through its serde form.
//!
//! The value is written straight into the statement's argument buffer and read
//! straight from the row's bytes, with no JSON tree and no intermediate text
//! in between.

use crate::{
    column_type::{JSONB, JSONB_ARRAY, holds_json},
    json_text::{JSONB_VERSION, JsonText},
};
use serde::{Deserialize, Serialize};
use sqlx::{
    Decode,
    Encode,
    Postgres,
    Type,
    encode::IsNull,
    error::BoxDynError,
    postgres::{PgArgumentBuffer, PgHasArrayType, PgTypeInfo, PgValueRef},
};

/// A value held in a JSON column as the text its serde form writes.
///
/// Bound, it declares its parameter `jsonb`; a statement that stores it in a
/// `json` column casts it there. Read, it accepts a `json` and a `jsonb`
/// column alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonColumn<T>(pub T);

// Hand-written because no derive declares a column type: the parameter is
// `jsonb`, and a `json` column is read as well.
impl<T> Type<Postgres> for JsonColumn<T> {
    fn type_info() -> PgTypeInfo {
        JSONB
    }

    fn compatible(ty: &PgTypeInfo) -> bool {
        holds_json(ty)
    }
}

// Hand-written for the same reason: a batch of values is bound as `jsonb[]`.
impl<T> PgHasArrayType for JsonColumn<T> {
    fn array_type_info() -> PgTypeInfo {
        JSONB_ARRAY
    }
}

// Hand-written: the binary `jsonb` input format is a version byte followed by
// the JSON text, which no derive writes.
impl<T: Serialize> Encode<'_, Postgres> for JsonColumn<T> {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        let text: &mut Vec<u8> = buf;
        text.push(JSONB_VERSION);
        sonic_rs::to_writer(text, &self.0)?;
        Ok(IsNull::No)
    }
}

// Hand-written for the same reason: the column's text, without the binary
// `jsonb` version byte and checked to be UTF-8, is decoded by the value's own
// `Deserialize`.
impl<'r, T: Deserialize<'r>> Decode<'r, Postgres> for JsonColumn<T> {
    fn decode(value: PgValueRef<'r>) -> Result<JsonColumn<T>, BoxDynError> {
        Ok(JsonColumn(sonic_rs::from_str(JsonText::decode(value)?.as_str())?))
    }
}

#[cfg(test)]
mod tests {
    use crate::{column_type::JSONB, json_column::JsonColumn};
    use pretty_assertions::assert_eq;
    use sqlx::{Encode, Postgres, Type, encode::IsNull, postgres::PgArgumentBuffer};
    use std::collections::BTreeMap;

    #[test]
    fn a_value_is_bound_as_jsonb_version_one_followed_by_its_text() {
        let mut buffer = PgArgumentBuffer::default();
        let members = BTreeMap::from([("a", 1.5), ("b", -0.25)]);
        let written = <JsonColumn<&BTreeMap<&str, f64>> as Encode<'_, Postgres>>::encode_by_ref(&JsonColumn(&members), &mut buffer).expect("serialisable");
        assert!(matches!(written, IsNull::No));
        assert_eq!(&buffer[..], b"\x01{\"a\":1.5,\"b\":-0.25}");
    }

    #[test]
    fn a_list_of_strings_is_bound_as_its_json_array() {
        let mut buffer = PgArgumentBuffer::default();
        let labels = ["FR", "Rennes"].map(str::to_owned);
        let written = <JsonColumn<&[String]> as Encode<'_, Postgres>>::encode_by_ref(&JsonColumn(&labels[..]), &mut buffer).expect("serialisable");
        assert!(matches!(written, IsNull::No));
        assert_eq!(&buffer[..], b"\x01[\"FR\",\"Rennes\"]");
    }

    #[test]
    fn the_parameter_is_declared_jsonb() {
        assert_eq!(<JsonColumn<()> as Type<Postgres>>::type_info(), JSONB);
    }
}
