//! One subscription's place, as the tree holds it, and which relations have
//! one.

use crate::partitioned_rtree::Indexed;
use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, planar::PlanarGeometry, reach_region::ReachRegion};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use rstar::{AABB, RTreeObject};

/// The box a single subscription's `geoQ` can match inside.
///
/// The envelope is the one rectangle holding the [`ReachRegion`] of the
/// subscription's relation against its reference: every geometry the `geoQ`
/// matches meets it. It never under-covers; what it over-covers the caller's
/// exact judgement rejects. A region that wraps across the antimeridian is
/// held as the full longitude band it spans, the one box an R-tree object
/// carries.
#[derive(Debug, Clone, PartialEq)]
pub struct SubEntry {
    /// Subscription identifier.
    pub subscription_id: Identifier,
    /// Bounding box every geometry the `geoQ` matches meets.
    pub envelope: AABB<[f64; 2]>,
}

/// Whether a subscription's `geoQ` can be found by place.
#[derive(Debug, Clone, PartialEq)]
pub enum SubscriptionPlacement {
    /// Every geometry the relation matches meets the entry's box.
    Boxed(SubEntry),
    /// No one box short of the whole plane holds what the relation matches:
    /// clause 4.10 `disjoint` and a `near` with only a `minDistance` match away
    /// from the reference, and a reference with no coordinates has no box.
    Unboxed,
}

impl SubscriptionPlacement {
    /// The placement of the `geoQ` relating `georel` to the projected
    /// reference geometry `reference`, for the subscription `subscription_id`.
    ///
    /// Takes the reference and the relation rather than a compiled
    /// subscription: this crate indexes places, and knowing what else a
    /// subscription carries would make an R-tree a subscription cache.
    #[must_use]
    pub fn of(subscription_id: Identifier, reference: &PlanarGeometry, georel: &GeoRel) -> SubscriptionPlacement {
        ReachRegion::of(georel, reference)
            .covering_rect()
            .map_or(SubscriptionPlacement::Unboxed, |rect| {
                SubscriptionPlacement::Boxed(SubEntry {
                    subscription_id,
                    envelope: AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y]),
                })
            })
    }
}

impl Indexed for SubEntry {
    type Id = Identifier;

    fn id(&self) -> &Identifier {
        &self.subscription_id
    }
}

impl RTreeObject for SubEntry {
    type Envelope = AABB<[f64; 2]>;

    fn envelope(&self) -> AABB<[f64; 2]> {
        self.envelope
    }
}
