//! The port the expiry sweep removes the Entity Maps past their `expiresAt`
//! through.

use crate::store::EntityMapStoreFuture;
use chrono::{DateTime, Utc};

/// Removes the Entity Maps whose expiry has passed.
///
/// The store's own clock already hides such a map from every read and change
/// of the live maps, so the sweep frees what stays stored rather than making
/// it invisible.
pub trait ExpiredEntityMaps: Send + Sync + 'static {
    /// Remove every Entity Map whose expiry is at or before `cutoff`, returning how many.
    fn delete_expired(&self, cutoff: DateTime<Utc>) -> EntityMapStoreFuture<'_, u64>;
}
