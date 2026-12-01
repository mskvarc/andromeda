//! A compiled subscription with the work of filing its `geoQ` already done.
//!
//! The candidate index changes the version in force and the filing of its
//! `geoQ` under one exclusive guard. What costs time and needs no guard, the
//! envelope and reach of the reference geometry, is built here before the guard
//! is taken. The placement is built from the subscription it travels with, so
//! the filing cannot diverge from the version put in force.

use crate::{compiled::CompiledSubscription, geo_filing::GeoPlacement};
use std::sync::Arc;

/// A compiled subscription ready to be put in force in a candidate index.
#[derive(Debug)]
pub struct IndexedSubscription {
    /// The subscription to put in force.
    compiled: Arc<CompiledSubscription>,
    /// Where its `geoQ` is filed, `None` when it has none to file.
    placement: Option<GeoPlacement>,
}

impl IndexedSubscription {
    /// `compiled` with the placement of its `geoQ`.
    #[must_use]
    pub fn new(compiled: Arc<CompiledSubscription>) -> IndexedSubscription {
        let placement = GeoPlacement::of(&compiled);
        IndexedSubscription { compiled, placement }
    }

    /// The subscription and the placement of its `geoQ`.
    pub(crate) fn into_parts(self) -> (Arc<CompiledSubscription>, Option<GeoPlacement>) {
        (self.compiled, self.placement)
    }
}
