//! Bounded Entity Map expiry policy.

use crate::{error::EntityMapError, store::expired_entity_maps::ExpiredEntityMaps};
use chrono::{DateTime, Utc};
use std::sync::Arc;

/// Independently scheduled deletion of Entity Maps past their `expiresAt`.
pub struct EntityMapExpiry {
    /// The Entity Maps past their `expiresAt` the sweep deletes.
    expired: Arc<dyn ExpiredEntityMaps>,
}

impl EntityMapExpiry {
    /// Construct expiry deleting through `expired`.
    pub const fn new(expired: Arc<dyn ExpiredEntityMaps>) -> EntityMapExpiry {
        EntityMapExpiry { expired }
    }

    /// Delete Entity Maps due at the explicit execution cutoff, returning how many.
    ///
    /// # Errors
    ///
    /// [`EntityMapError::Persistence`] when the store cannot delete the maps
    /// that are due.
    pub async fn execute(&self, cutoff: DateTime<Utc>) -> Result<u64, EntityMapError> {
        self.expired.delete_expired(cutoff).await
    }
}
