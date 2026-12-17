//! What a Snapshot control record that no longer reads back as a Snapshot looks
//! like.
//!
//! The broker only ever writes values it validated, so each variant is a column
//! of `snapshots` or `snapshot_preparation` holding something the broker never
//! wrote: a restore from another release, or manual surgery. Each names the
//! column and carries the parser's own rejection.

use andromeda_context_space::snapshot_key::SnapshotKeyError;
use andromeda_ngsi_ld_lexicon::{duration::error::Iso8601DurationError, identifier::IdentifierParseError};
use andromeda_ngsi_ld_model::snapshot::SnapshotPriorityParseError;
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use andromeda_postgresql_stored_values::registry::UnknownCompactCode;
use std::num::TryFromIntError;
use thiserror::Error;

/// A stored Snapshot column that does not parse back into its domain type.
#[derive(Debug, Error)]
pub enum StoredSnapshotError {
    /// The `snapshot_key` column is not a surrogate key.
    #[error("a stored snapshot key is not a surrogate key: {0}")]
    Key(#[source] SnapshotKeyError),
    /// The `id` column is not a URI.
    #[error("a stored snapshot id is not a URI: {0}")]
    Id(#[source] IdentifierParseError),
    /// The `status` column holds a code the status registry never assigned.
    #[error("a stored snapshot status is not a known code: {0}")]
    Status(#[source] UnknownCompactCode),
    /// The `snapshot_lifetime_interval` column holds an interval no ISO 8601
    /// duration is held as.
    #[error("a stored snapshotLifetime is no duration: {0}")]
    Lifetime(#[source] Iso8601DurationError),
    /// The `snapshot_priority` column is outside the range a priority allows.
    #[error("a stored snapshotPriority is not a valid priority: {0}")]
    Priority(#[source] SnapshotPriorityParseError),
    /// The `snapshot_priority` column does not fit the byte a priority is.
    #[error("a stored snapshotPriority does not fit a priority: {0}")]
    PriorityWidth(#[source] TryFromIntError),
    /// The `endpoint` column is not a URL.
    #[error("a stored snapshot endpoint is not a URL: {0}")]
    Endpoint(#[source] url::ParseError),
    /// The `queries_details` column does not deserialize.
    #[error("the stored snapshot queriesDetails do not deserialize: {}", JsonErrorText::new(.0))]
    QueriesDetails(#[source] sonic_rs::Error),
    /// The `temporal_queries_details` column does not deserialize.
    #[error("the stored snapshot temporalQueriesDetails do not deserialize: {}", JsonErrorText::new(.0))]
    TemporalQueriesDetails(#[source] sonic_rs::Error),
    /// The `snapshot_queries` column does not deserialize.
    #[error("the stored snapshotQueries do not deserialize: {}", JsonErrorText::new(.0))]
    SnapshotQueries(#[source] sonic_rs::Error),
    /// The `snapshot_temporal_queries` column does not deserialize.
    #[error("the stored snapshotTemporalQueries do not deserialize: {}", JsonErrorText::new(.0))]
    SnapshotTemporalQueries(#[source] sonic_rs::Error),
    /// The `query_context` column is not an admissible JSON `@context`.
    #[error("the stored snapshot query context is not an admissible JSON literal: {}", JsonErrorText::new(.0))]
    QueryContext(#[source] sonic_rs::Error),
    /// The `receiver_info` column does not deserialize.
    #[error("the stored snapshot receiverInfo does not deserialize: {}", JsonErrorText::new(.0))]
    ReceiverInfo(#[source] sonic_rs::Error),
}
