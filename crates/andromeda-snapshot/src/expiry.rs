//! Bounded snapshot expiry policy.

use crate::{error::SnapshotError, store::snapshot_lifetime::SnapshotLifetime};
use chrono::{DateTime, Utc};
use std::sync::Arc;

/// Independently scheduled deletion of expired snapshots.
pub struct SnapshotExpiry {
    /// Deletes the Snapshots whose expiry has passed.
    lifetime: Arc<dyn SnapshotLifetime>,
}

impl SnapshotExpiry {
    /// Construct expiry deleting through `lifetime`.
    pub const fn new(lifetime: Arc<dyn SnapshotLifetime>) -> SnapshotExpiry {
        SnapshotExpiry { lifetime }
    }

    /// Delete snapshots due at the explicit execution cutoff.
    ///
    /// # Errors
    ///
    /// Returns the [`SnapshotError`] reported by the store when the bounded
    /// deletion does not complete.
    pub async fn execute(&self, cutoff: DateTime<Utc>) -> Result<u64, SnapshotError> {
        self.lifetime.delete_expired(cutoff).await
    }
}
