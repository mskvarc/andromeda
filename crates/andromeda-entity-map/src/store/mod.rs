//! The replaceable storage capabilities for Entity Maps, one per capability
//! their callers use, and the shapes they answer with.
//!
//! An Entity Map is shared state of a distributed query (clause 5.5.14): a
//! follow-up page may reach any instance serving the same tenant, so the store
//! is durable and tenant-scoped rather than a per-process cache. Expiry is
//! decided by the store's own clock, so every instance sharing the store
//! agrees on what is live.

use crate::error::EntityMapError;
use std::{future::Future, pin::Pin};

pub mod entity_map_records;
pub mod expired_entity_maps;

/// Owned future returned by an object-safe Entity Map store implementation.
pub type EntityMapStoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, EntityMapError>> + Send + 'a>>;

/// Whether an Entity Map mutation found a live stored map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityMapMutation {
    /// The mutation was applied to a live map.
    Applied,
    /// The map was absent or had expired.
    Missing,
}

#[cfg(test)]
mod tests {
    use crate::store::EntityMapMutation;
    use pretty_assertions::assert_ne;

    #[test]
    fn mutation_outcomes_distinguish_applied_from_missing() {
        assert_ne!(EntityMapMutation::Applied, EntityMapMutation::Missing);
    }
}
