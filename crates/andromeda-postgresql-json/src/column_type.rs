//! The `PostgreSQL` types a JSON column or parameter is declared as.
//!
//! The OIDs are fixed by the `PostgreSQL` catalogue (`pg_type`), so a type is
//! declared by its OID and never looked up by name on a connection.

use sqlx::postgres::{PgTypeInfo, types::Oid};

/// `json`: the text a client wrote, kept byte for byte.
pub(crate) const JSON: PgTypeInfo = PgTypeInfo::with_oid(Oid(114));

/// `jsonb`: the decomposed binary form, printed back as normalised text.
pub(crate) const JSONB: PgTypeInfo = PgTypeInfo::with_oid(Oid(3802));

/// `jsonb[]`, the array a batch of `jsonb` parameters is bound as.
pub(crate) const JSONB_ARRAY: PgTypeInfo = PgTypeInfo::with_oid(Oid(3807));

/// Whether a column of type `ty` holds JSON text this crate reads: `json` or
/// `jsonb`.
pub(crate) fn holds_json(ty: &PgTypeInfo) -> bool {
    *ty == JSON || *ty == JSONB
}

#[cfg(test)]
mod tests {
    use crate::column_type::{JSON, JSONB, JSONB_ARRAY, holds_json};
    use sqlx::{Postgres, Type};

    #[test]
    fn json_and_jsonb_columns_hold_json_and_nothing_else_does() {
        assert!(holds_json(&JSON));
        assert!(holds_json(&JSONB));
        assert!(!holds_json(&JSONB_ARRAY));
        assert!(!holds_json(&<String as Type<Postgres>>::type_info()));
        assert!(!holds_json(&<Vec<u8> as Type<Postgres>>::type_info()));
    }
}
