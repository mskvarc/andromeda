//! The port Snapshot control records are kept through: created, read,
//! patched and deleted one at a time, and resolved to the branch each one
//! publishes.

use crate::{error::SnapshotError, store::InsertSnapshotParams};
use andromeda_context_space::snapshot_target::SnapshotTarget;
use andromeda_ngsi_ld_lexicon::{duration::Iso8601Duration, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    key_value_pair::KeyValuePair,
    snapshot::{Snapshot, SnapshotPriority},
};
use chrono::{DateTime, Utc};
use futures::future::BoxFuture;
use url::Url;

/// Storing Snapshot control records and resolving the branches they publish.
pub trait SnapshotRecords: Send + Sync + 'static {
    /// Persist a new snapshot record.
    fn create<'life0, 'life1, 'async_trait>(&'life0 self, params: InsertSnapshotParams<'life1>) -> BoxFuture<'async_trait, Result<(), SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Retrieve a snapshot record.
    fn get<'life0, 'life1, 'async_trait>(&'life0 self, id: &'life1 Identifier) -> BoxFuture<'async_trait, Result<Option<Snapshot>, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Whether a snapshot with this identifier exists.
    fn exists<'life0, 'life1, 'async_trait>(&'life0 self, id: &'life1 Identifier) -> BoxFuture<'async_trait, Result<bool, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Resolve the durable context branch owned by a Snapshot identifier.
    fn target<'life0, 'life1, 'async_trait>(&'life0 self, id: &'life1 Identifier) -> BoxFuture<'async_trait, Result<Option<SnapshotTarget>, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// The published branch of every Snapshot the tenant holds, each a target
    /// Snapshot-scoped Subscriptions may be stored under.
    fn published_targets<'life0, 'async_trait>(&'life0 self) -> BoxFuture<'async_trait, Result<Vec<SnapshotTarget>, SnapshotError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait;

    /// Apply mutable Snapshot metadata and expiry. Returns rows affected.
    fn update_metadata<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
        lifetime: Option<&'life2 Iso8601Duration>,
        priority: Option<SnapshotPriority>,
        endpoint: Option<Option<&'life3 Url>>,
        receiver_info: Option<Option<Vec<KeyValuePair>>>,
        new_expires_at: Option<DateTime<Utc>>,
    ) -> BoxFuture<'async_trait, Result<u64, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait;

    /// Delete a snapshot and everything frozen under it. Returns rows affected.
    fn delete<'life0, 'life1, 'async_trait>(&'life0 self, id: &'life1 Identifier) -> BoxFuture<'async_trait, Result<u64, SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Record that a snapshot was read.
    fn touch_last_used<'life0, 'life1, 'async_trait>(&'life0 self, id: &'life1 Identifier) -> BoxFuture<'async_trait, Result<(), SnapshotError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;
}
