//! `PostgreSQL` `json` and `jsonb` column types.
//!
//! A JSON column is read as the text it holds and bound as the text a value
//! writes: the borrowed [`json_text::JsonText`] view for a typed decoder that
//! reads in place, [`raw_json_column::RawJsonColumn`] for JSON text held
//! beyond the row, [`json_column::JsonColumn`] for a value read or bound
//! through its serde form. None builds a JSON tree. The binary `jsonb` wire
//! format opens with a version byte; it is written and stripped here and
//! nowhere else.
//!
//! The context store, the temporal store and the attribute instance rows they
//! share all hold JSON columns, so the column types live in a crate of their
//! own that each of them depends on.

mod column_type;
pub mod json_column;
pub mod json_text;
pub mod raw_json_column;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: ["andromeda-json-literal"],
    allow_workspace_dev_dependencies: [],
    allow_production_dependencies: ["sqlx"],
}
