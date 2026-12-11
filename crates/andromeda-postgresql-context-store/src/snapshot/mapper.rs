//! Row-to-domain conversions for snapshot records.

use crate::{
    error::ContextStoreError,
    snapshot::{status_code::status_of, stored_snapshot_error::StoredSnapshotError},
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_lexicon::{duration::Iso8601Duration, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    key_value_pair::KeyValuePair,
    query::body::Query,
    snapshot::{ExecutionResultDetails, Snapshot, SnapshotPriority},
    snapshot_filter::PurgeCandidate,
};
use andromeda_postgresql_json::json_text::JsonText;
use andromeda_postgresql_schema::snapshot::{SnapshotPreparation, Snapshots};
use andromeda_postgresql_stored_values::snapshot_status::SnapshotStatusCode;
use sea_query::Iden;
use serde::de::DeserializeOwned;
use sqlx::{Row, postgres::PgRow};
use url::Url;

/// Deserialize an optional JSON column into a typed `Option<T>`, decoded by
/// the streaming reader straight from the column's text.
///
/// `unreadable` names the column in the failure, so the JSON columns of one
/// record are told apart without carrying the column's text.
///
/// # Errors
///
/// Returns [`ContextStoreError::Database`] when the column cannot be read, and
/// [`ContextStoreError::StoredSnapshot`] when the stored JSON does not
/// deserialize into `T`.
pub fn deserialize_json_column<T: DeserializeOwned>(
    row: &PgRow,
    column: impl Iden + Copy,
    unreadable: fn(sonic_rs::Error) -> StoredSnapshotError,
) -> Result<Option<T>, ContextStoreError> {
    let text: Option<JsonText<'_>> = row.try_get(column.unquoted())?;
    Ok(text.map(|text| sonic_rs::from_str(text.as_str()).map_err(unreadable)).transpose()?)
}

/// Read the `@context` a Snapshot's queries run under from its `snapshots` row.
///
/// # Errors
///
/// Returns [`ContextStoreError::Database`] when the column cannot be read, and
/// [`ContextStoreError::StoredSnapshot`] when its JSON is not an admissible
/// literal.
pub fn row_query_context(row: &PgRow) -> Result<JsonLiteral, ContextStoreError> {
    let text: JsonText<'_> = row.try_get(Snapshots::QueryContext.unquoted())?;
    Ok(sonic_rs::from_str(text.as_str()).map_err(StoredSnapshotError::QueryContext)?)
}

/// Convert a `snapshots` row into the domain [`Snapshot`].
///
/// # Errors
///
/// Returns [`ContextStoreError::Database`] when a column cannot be read, and
/// [`ContextStoreError::StoredSnapshot`] when a stored value no longer parses
/// back into its domain type: the Snapshot URI, the status code, the lifetime
/// duration, the priority, the endpoint URL, or one of the JSON-encoded members.
pub fn row_to_snapshot(row: &PgRow) -> Result<Snapshot, ContextStoreError> {
    // An unassigned status code is a typed decode failure naming the registry
    // rather than an opaque sqlx one.
    let status_code: i16 = row.try_get("status")?;
    let status = status_of(SnapshotStatusCode::try_from(status_code).map_err(StoredSnapshotError::Status)?);

    let queries_details: Option<Vec<ExecutionResultDetails>> =
        deserialize_json_column(row, SnapshotPreparation::QueriesDetails, StoredSnapshotError::QueriesDetails)?;
    let temporal_queries_details: Option<Vec<ExecutionResultDetails>> =
        deserialize_json_column(row, SnapshotPreparation::TemporalQueriesDetails, StoredSnapshotError::TemporalQueriesDetails)?;
    let snapshot_queries: Option<Vec<Query>> = deserialize_json_column(row, Snapshots::SnapshotQueries, StoredSnapshotError::SnapshotQueries)?;
    let snapshot_temporal_queries: Option<Vec<Query>> =
        deserialize_json_column(row, Snapshots::SnapshotTemporalQueries, StoredSnapshotError::SnapshotTemporalQueries)?;
    let receiver_info: Option<Vec<KeyValuePair>> = deserialize_json_column(row, Snapshots::ReceiverInfo, StoredSnapshotError::ReceiverInfo)?;

    Ok(Snapshot::builder()
        .id(stored_id(row)?)
        .snapshot_queries(snapshot_queries)
        .snapshot_temporal_queries(snapshot_temporal_queries)
        .snapshot_lifetime(stored_lifetime(row)?)
        .snapshot_priority(stored_priority(row)?)
        .endpoint(stored_endpoint(row)?)
        .receiver_info(receiver_info)
        .status(status)
        .queries_details(queries_details)
        .temporal_queries_details(temporal_queries_details)
        .created_at(row.try_get("created_at")?)
        .modified_at(row.try_get("modified_at")?)
        .expires_at(row.try_get("expires_at")?)
        .last_used_at(row.try_get("last_used_at")?)
        .build())
}

/// Convert a `snapshots` row into what the purge filter reads of the Snapshot
/// (clause 5.16.7).
///
/// # Errors
///
/// Returns [`ContextStoreError::Database`] when a column cannot be read, and
/// [`ContextStoreError::StoredSnapshot`] when the Snapshot URI, the lifetime
/// duration, the priority or the endpoint URL no longer parses back into its
/// domain type.
pub fn row_to_purge_candidate(row: &PgRow) -> Result<PurgeCandidate, ContextStoreError> {
    Ok(PurgeCandidate::builder()
        .id(stored_id(row)?)
        .snapshot_lifetime(stored_lifetime(row)?)
        .snapshot_priority(stored_priority(row)?)
        .endpoint(stored_endpoint(row)?)
        .build())
}

/// The Snapshot URI a row's `id` column holds.
fn stored_id(row: &PgRow) -> Result<Identifier, ContextStoreError> {
    let id: String = row.try_get(Snapshots::Id.unquoted())?;
    Ok(id.parse::<Identifier>().map_err(StoredSnapshotError::Id)?)
}

/// The lifetime a row's `snapshot_lifetime` column holds.
fn stored_lifetime(row: &PgRow) -> Result<Option<Iso8601Duration>, ContextStoreError> {
    Ok(row
        .try_get::<Option<String>, _>(Snapshots::SnapshotLifetime.unquoted())?
        .as_deref()
        .map(str::parse::<Iso8601Duration>)
        .transpose()
        .map_err(StoredSnapshotError::Lifetime)?)
}

/// The priority a row's `snapshot_priority` column holds.
///
/// The column is `SMALLINT`, so it is narrowed back to the byte the domain
/// type validates before the domain range check runs.
fn stored_priority(row: &PgRow) -> Result<SnapshotPriority, ContextStoreError> {
    let raw: i16 = row.try_get(Snapshots::SnapshotPriority.unquoted())?;
    let byte = u8::try_from(raw).map_err(StoredSnapshotError::PriorityWidth)?;
    Ok(SnapshotPriority::try_from(byte).map_err(StoredSnapshotError::Priority)?)
}

/// The endpoint a row's `endpoint` column holds.
fn stored_endpoint(row: &PgRow) -> Result<Option<Url>, ContextStoreError> {
    Ok(row
        .try_get::<Option<String>, _>(Snapshots::Endpoint.unquoted())?
        .map(|value| Url::parse(&value))
        .transpose()
        .map_err(StoredSnapshotError::Endpoint)?)
}
