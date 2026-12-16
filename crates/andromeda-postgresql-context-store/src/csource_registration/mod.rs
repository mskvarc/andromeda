//! Persistence layer for context source registrations.

/// The tenant's claim lock, and how the writes that take it begin.
pub mod claim_lock;
/// Reading the information rows of a set of registrations.
pub mod information_read;
/// A registration's `information` as its rows, and back.
pub mod information_rows;
/// Writing a registration's `information` as its rows.
pub mod information_write;
/// Asking the live Entities a registration admission question inside a
/// registration write.
mod local_presence;
/// Row-to-domain mapping for context source registrations.
pub mod mapper;
/// The number the `mode` column stores a forwarding mode as.
pub mod mode_code;
/// The number a registration stores a clause 4.20 operation as.
pub mod operation_code;
/// Rendering stored identifier-pattern restatements again after a rendering
/// change.
pub mod pattern_forms_refresh;
/// The exclusive and redirect registrations that may claim what a local write
/// stores, read in the write's own transaction.
pub mod proxied_claims;
/// The columns of a registration row as the values a write binds.
mod registration_columns;
/// Deleting registrations, one by identifier and every one an expiry sweep
/// finds due.
mod registration_deletion;
/// The row lock an update or a deletion holds its registration with, and the
/// read under it.
mod registration_hold;
/// The lookups of the registrations a request may reach, and how they are
/// planned.
mod registration_lookup;
/// The read side of the registration store.
mod registration_read;
/// The statements the registration store builds on.
mod registration_statements;
/// PostgreSQL registration store.
pub mod registration_store;
/// The creations and replacements of the registration store.
mod registration_write;
/// The registry's possibly available types and attributes (clause 5.7.11).
pub mod registry_type_source;
/// The number the delivery state stores a registration's health as.
pub mod status_code;
/// What a set of information rows that no write produces looks like.
pub mod stored_information_error;
/// What a registration row that no longer reads back as a registration looks like.
pub mod stored_registration_error;
