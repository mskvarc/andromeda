//! The port Snapshots end their lifetime through: past their expiry, beyond
//! the tenant quotas, or selected by a purge filter (clause 5.16.7).

use crate::error::SnapshotError;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::snapshot_filter::PurgeCandidate;
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;

/// Removing Snapshots whose lifetime is over.
pub trait SnapshotLifetime: Send + Sync + 'static {
    /// Every snapshot, as the purge filter reads it (clause 5.16.7).
    fn purge_candidates<'life0, 'async_trait>(&'life0 self) -> BoxFuture<'async_trait, Result<Vec<PurgeCandidate>, SnapshotError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Delete one snapshot found by a purge filter. Returns rows affected.
    fn delete_one<'life0, 'life1, 'async_trait>(&'life0 self, id: &'life1 Identifier) -> BoxFuture<'async_trait, Result<u64, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Delete snapshots due at or before an explicit cutoff, returning the count removed.
    fn delete_expired<'life0, 'async_trait>(&'life0 self, cutoff: DateTime<Utc>) -> BoxFuture<'async_trait, Result<u64, SnapshotError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Enforce optional tenant-wide Snapshot count and materialized-byte quotas.
    ///
    /// Victims are removed in deterministic policy order: lower priority,
    /// earlier expiry, older last use, then lexicographically smaller URI.
    fn enforce_quotas<'life0, 'async_trait>(
        &'life0 self,
        count_quota: Option<usize>,
        byte_quota: Option<u64>,
    ) -> BoxFuture<'async_trait, Result<Vec<Identifier>, SnapshotError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;
}
