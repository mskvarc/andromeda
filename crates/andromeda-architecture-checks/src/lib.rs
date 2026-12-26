//! The architecture checks shared by Andromeda's workspace crates.
//!
//! The checks cover dependency boundaries, SQL fragments, workspace-wide
//! architecture invariants, and raw constants.
//!
//! The exported declarative macros generate the caller-side tests, so failures
//! continue to identify the crate that broke its boundary.

pub mod advisory_rulings;
pub mod architecture;
pub mod auditable_build;
pub mod background_spawn;
pub mod comment_hygiene;
mod comment_lexer;
pub mod compose_version;
pub mod configuration_description;
pub mod configuration_layering;
pub mod configuration_ownership;
pub mod conformance_statement;
pub mod dependencies;
pub mod detail_message;
pub mod detail_message_baseline;
pub mod encoded_geometry_reading;
pub mod generated_artifact;
pub mod geometry_box_test;
pub mod god_file;
pub mod json_library;
pub mod licence_policy;
pub mod linked_retrieval;
pub mod manifest_hygiene;
pub mod module_naming;
pub mod named_snapshot;
pub mod orphan_snapshot;
pub mod outbound_http_client;
pub mod package_metadata;
pub mod percent_encoding;
pub mod q_reading;
pub mod raw_constant;
pub mod raw_sql;
pub mod raw_sql_shape;
pub mod registration_matching;
pub mod request_body_bounding;
pub mod route_layering;
pub mod scope_grammar;
pub mod shared_test_id;
mod source_imports;
mod source_scan;
pub mod sql;
pub mod state_codec_boundary;
pub mod string_typed_error;
mod suite_test;
pub mod super_import;
pub mod swallowed_row_decode;
pub mod task_runtime_boundary;
mod test_only;
pub mod time_handling;
pub mod toolchain_pin;
pub mod trait_capability;
pub mod trait_capability_baseline;
pub mod type_erased_error;
pub mod untyped_json;
mod workspace_file;
mod workspace_manifest;

/// Declarative macros that generate caller-side architecture tests.
#[macro_use]
mod macros;
