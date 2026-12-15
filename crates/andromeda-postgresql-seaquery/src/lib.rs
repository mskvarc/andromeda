//! The PostgreSQL adapter of sea-query: the one crate that spells SQL and
//! hands it to the driver.
//!
//! Everything here is dialect vocabulary with no NGSI-LD in it: the `PostGIS`,
//! `ltree`, `jsonb` and array operators sea-query has no native constructor
//! for, the casts a fragment needs, the utility commands (schema and database
//! DDL, settings, maintenance, `TimescaleDB` procedures) sea-query has no form
//! for, and the execution of every statement: [`statement::Statement`] for a
//! statement with bound values, [`command::Command`] for a utility command,
//! and [`committing_statement::CommittingStatement`] for the last statement of
//! a transaction, sent with its commit. Each renders privately, so statement
//! text never leaves this crate as a string and no other crate builds SQL.
//!
//! It knows nothing of the query languages ETSI GS CIM 009 v1.9.1 defines
//! (that translation is `andromeda-postgresql-query`, built on these
//! primitives) and it names no broker relation, which is
//! `andromeda-postgresql-schema`.

pub mod advisory_lock;
pub mod aggregate;
mod binding_identity;
pub mod bit_string;
pub mod boolean_projection;
pub mod boolean_test;
#[cfg(any(test, feature = "test-support"))]
pub mod bound_value_type;
pub mod branch;
pub mod calendar_period;
pub mod cast;
pub mod catalog_function;
pub mod changes_since_vacuum;
pub mod check_constraint;
pub mod chunk_skipping;
pub mod clock;
pub mod collation;
pub mod column_reference;
pub mod columnstore_catalog;
pub mod columnstore_chunk;
pub mod columnstore_conversion;
pub mod columnstore_enablement;
pub mod command;
pub mod committing_statement;
pub mod conflict_image;
pub mod database_definition;
pub mod date_field;
pub mod datetime;
pub mod ddl_statement;
pub mod delete_using;
pub mod explain;
pub mod extension_creation;
pub mod extension_removal;
pub mod extension_update;
pub mod externally_bound;
pub mod fenced_relation;
pub mod gin_index;
mod identifier;
pub mod interval;
pub mod introspection;
#[cfg(feature = "test-support")]
pub mod json_record;
pub mod json_type;
pub mod jsonb;
pub mod literal;
pub mod lock_wait_bound;
pub mod ltree;
pub mod maintenance;
pub mod numeric_special;
pub mod open_instant;
pub mod operator;
pub mod pg_array;
pub mod pg_operator;
pub mod pg_type;
pub mod pooler_console;
pub mod postgis;
pub mod postgis_envelope;
#[cfg(feature = "test-support")]
pub mod query_name_rewrite;
pub mod queue;
pub mod relation_copy;
pub mod relation_lock;
pub mod relation_truncation;
mod rendered_text;
pub mod repack;
pub mod repack_catalog;
pub mod returning_image;
pub mod rounding;
pub mod row_rejection;
pub mod rowstore_chunk;
pub mod scalar_subquery;
pub mod schema_definition;
pub mod schema_migration;
#[cfg(feature = "test-support")]
pub mod seal_conversion;
pub mod search_path;
pub mod sequence;
pub mod session_termination;
pub mod setting;
pub mod spelled_value;
pub mod spherical_distance;
pub mod spliced_case;
pub mod statement;
pub mod statement_arguments;
pub mod statement_planning;
pub mod statement_shapes;
pub mod statement_slot;
#[cfg(any(test, feature = "test-support"))]
pub mod statement_snapshot;
mod statement_text;
pub mod statistics_object;
pub mod structured_value;
pub mod supplied_membership;
pub mod system_catalog;
pub mod temporary_table;
#[cfg(feature = "test-support")]
pub mod test_extension;
#[cfg(feature = "test-support")]
pub mod test_role;
#[cfg(any(test, feature = "test-support"))]
pub mod test_trigger;
pub mod time_bin;
pub mod timescale;
pub mod timescale_job;
pub mod timescale_scheduler;
pub mod transaction;
pub mod transaction_id;
pub mod trigger_switch;
pub mod trigram;
pub mod unnest;
mod value_binding;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
    ],
    allow_workspace_dev_dependencies: [
    ],
    allow_production_dependencies: ["sea-query", "sqlx", "sqlx-core"],
}
