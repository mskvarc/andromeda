//! A JSON value held as its text, bound to a `jsonb` parameter or read from a
//! `json` or `jsonb` column as that text.
//!
//! The text is bound as it is, behind the binary `jsonb` version byte, with no
//! serializer in between. Text read back is what the server's own JSON parser
//! accepted and printed, so it is held without being validated again.

use crate::{
    column_type::{JSONB, JSONB_ARRAY, holds_json},
    json_text::{JSONB_VERSION, JsonText},
};
use andromeda_json_literal::raw_json::RawJson;
use sqlx::{
    Decode,
    Encode,
    Postgres,
    Type,
    encode::IsNull,
    error::BoxDynError,
    postgres::{PgArgumentBuffer, PgHasArrayType, PgTypeInfo, PgValueRef},
};

/// The text of one JSON value in a JSON column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawJsonColumn(pub RawJson);

// Hand-written because no derive declares a column type: the parameter is
// `jsonb`, and a `json` column is read as well.
impl Type<Postgres> for RawJsonColumn {
    fn type_info() -> PgTypeInfo {
        JSONB
    }

    fn compatible(ty: &PgTypeInfo) -> bool {
        holds_json(ty)
    }
}

// Hand-written for the same reason: a batch of texts is bound as `jsonb[]`.
impl PgHasArrayType for RawJsonColumn {
    fn array_type_info() -> PgTypeInfo {
        JSONB_ARRAY
    }
}

// Hand-written: the binary `jsonb` input format is a version byte followed by
// the JSON text, which no derive writes.
impl Encode<'_, Postgres> for RawJsonColumn {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        let text: &mut Vec<u8> = buf;
        text.reserve(1 + self.0.as_bytes().len());
        text.push(JSONB_VERSION);
        text.extend_from_slice(self.0.as_bytes());
        Ok(IsNull::No)
    }

    fn size_hint(&self) -> usize {
        1 + self.0.as_bytes().len()
    }
}

// Hand-written for the same reason: the column's text, without the binary
// `jsonb` version byte, is held as the server printed it.
impl<'r> Decode<'r, Postgres> for RawJsonColumn {
    fn decode(value: PgValueRef<'r>) -> Result<RawJsonColumn, BoxDynError> {
        Ok(RawJsonColumn(RawJson::trusted(JsonText::decode(value)?.as_str())))
    }
}

#[cfg(test)]
mod tests {
    use crate::{column_type::JSONB, raw_json_column::RawJsonColumn};
    use andromeda_json_literal::raw_json::RawJson;
    use pretty_assertions::assert_eq;
    use sqlx::{Encode, Postgres, Type, encode::IsNull, postgres::PgArgumentBuffer};

    #[test]
    fn a_text_is_bound_as_jsonb_version_one_followed_by_the_text_unchanged() {
        let mut buffer = PgArgumentBuffer::default();
        let column = RawJsonColumn(RawJson::trusted(r#"{"b": 1E2, "a": "\u00e9"}"#));
        let written = <RawJsonColumn as Encode<'_, Postgres>>::encode_by_ref(&column, &mut buffer).expect("a text binds");
        assert!(matches!(written, IsNull::No));
        assert_eq!(&buffer[..], b"\x01{\"b\": 1E2, \"a\": \"\\u00e9\"}");
    }

    #[test]
    fn the_parameter_is_declared_jsonb() {
        assert_eq!(<RawJsonColumn as Type<Postgres>>::type_info(), JSONB);
    }
}
