//! A compiled subscription with the work of placing its `geoQ` already done.
//!
//! The candidate index changes the version in force and its routing by place
//! under one exclusive guard. What costs time and needs no guard, the box of
//! the reference geometry, is built here before the guard is taken. The
//! placement is built from the subscription it travels with, so the routing
//! cannot diverge from the version put in force.

use crate::{compiled::CompiledSubscription, geo_routing::PlacedGeoQ};
use std::sync::Arc;

/// A compiled subscription ready to be put in force in a candidate index.
#[derive(Clone, Debug)]
pub struct IndexedSubscription {
    /// The subscription to put in force.
    compiled: Arc<CompiledSubscription>,
    /// Its `geoQ` with the box it is routed by, `None` when it is routed by
    /// type.
    placed: Option<PlacedGeoQ>,
}

impl IndexedSubscription {
    /// `compiled` with its `geoQ` placed.
    #[must_use]
    pub fn new(compiled: Arc<CompiledSubscription>) -> IndexedSubscription {
        let placed = PlacedGeoQ::of(&compiled);
        IndexedSubscription { compiled, placed }
    }

    /// The subscription and its placed `geoQ`.
    pub(crate) fn into_parts(self) -> (Arc<CompiledSubscription>, Option<PlacedGeoQ>) {
        (self.compiled, self.placed)
    }
}
