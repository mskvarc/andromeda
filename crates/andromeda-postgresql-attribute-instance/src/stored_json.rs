//! A JSON value a column or field holds as written by the codec that owns it.

use andromeda_json_literal::raw_json::RawJson;
use andromeda_postgresql_json::raw_json_column::RawJsonColumn;

/// The JSON text of a structured value, a geometry's members or an instance's
/// seals, exactly as its codec wrote it.
///
/// Two stored pieces are equal exactly when their codec wrote the same text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredJson(RawJson);

impl StoredJson {
    /// Hold `json` as it was written.
    #[must_use]
    pub const fn new(json: RawJson) -> StoredJson {
        StoredJson(json)
    }

    /// The JSON text.
    #[must_use]
    pub fn get(&self) -> &str {
        self.0.text()
    }

    /// The JSON as the `jsonb` column type carries it.
    #[must_use]
    pub fn into_column(self) -> RawJsonColumn {
        RawJsonColumn(self.0)
    }
}

impl From<RawJsonColumn> for StoredJson {
    fn from(column: RawJsonColumn) -> StoredJson {
        StoredJson(column.0)
    }
}
