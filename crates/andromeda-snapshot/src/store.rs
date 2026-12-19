//! The snapshot store ports, one per capability their callers use, and the
//! parameter shapes they take (clause 5.16).
//!
//! A snapshot freezes query results, so the store holds three things: the
//! snapshot record and its lifecycle, the frozen entities, and the frozen
//! temporal entities. The ports keep them apart rather than exposing a table
//! name, because a store that keeps frozen payloads somewhere else entirely
//! still answers the same questions.

pub mod preparation_jobs;
pub mod snapshot_lifetime;
pub mod snapshot_records;

use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_lexicon::{duration::Iso8601Duration, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    key_value_pair::KeyValuePair,
    query::body::Query,
    snapshot::{ExecutionResultDetails, Snapshot, SnapshotStatus},
};
use chrono::{DateTime, Utc};
use url::Url;

/// The typed columns of a snapshot record.
///
/// The policy layer hands over the typed values, lifetime and priority
/// representation once; the store encodes each JSON column from its type.
#[derive(Debug)]
pub struct InsertSnapshotParams<'a> {
    /// Snapshot identifier.
    pub id: &'a Identifier,
    /// Typed entity query definitions, serialized by the SQL adapter.
    pub snapshot_queries: Option<&'a [Query]>,
    /// Typed temporal query definitions, serialized by the SQL adapter.
    pub snapshot_temporal_queries: Option<&'a [Query]>,
    /// Resolved request `@context` used by the asynchronous query executor,
    /// held as the JSON the context resolved to.
    pub query_context: JsonLiteral,
    /// Typed ISO-8601 duration for the snapshot's lifetime.
    pub snapshot_lifetime: Option<&'a Iso8601Duration>,
    /// Numeric encoding of [`SnapshotPriority`](andromeda_ngsi_ld_model::snapshot::SnapshotPriority).
    pub snapshot_priority: i16,
    /// Endpoint URL.
    pub endpoint: Option<&'a Url>,
    /// Notification receiver info.
    pub receiver_info: Option<&'a [KeyValuePair]>,
    /// Current lifecycle status.
    pub status: SnapshotStatus,
    /// Source Snapshot identifier for clone preparation; absent for capture.
    pub clone_source_id: Option<&'a Identifier>,
    /// Entity-query execution details.
    pub queries_details: Option<&'a [ExecutionResultDetails]>,
    /// Temporal-query execution details.
    pub temporal_queries_details: Option<&'a [ExecutionResultDetails]>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last-modified timestamp.
    pub modified_at: DateTime<Utc>,
    /// Expiration timestamp.
    pub expires_at: DateTime<Utc>,
    /// Last-used timestamp, if set.
    pub last_used_at: Option<DateTime<Utc>>,
}

/// One durably claimed preparation job.
#[derive(Debug)]
pub struct SnapshotPreparationJob {
    /// Snapshot control resource being prepared.
    pub snapshot: Snapshot,
    /// Source Snapshot for clone jobs; absent for query capture jobs.
    pub clone_source_id: Option<Identifier>,
    /// Resolved request `@context` persisted with the preparation job.
    pub query_context: JsonLiteral,
}
