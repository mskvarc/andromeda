//! One subscription's place, as the tree holds it, and which relations have
//! one.

use crate::partitioned_rtree::Indexed;
use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, great_circle::great_circle_bounds, near_envelope::NearEnvelope, planar::PlanarGeometry};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use rstar::{AABB, RTreeObject};

/// The box a single subscription's `geoQ` can match inside.
///
/// The envelope is the reference geometry's great-circle bounds and, for a
/// `near` filter with a `maxDistance`, the [`NearEnvelope`] around them: every
/// point within that distance on the WGS 84 spheroid, which is where clause
/// 4.10 `near` is measured. It never under-covers; what it over-covers the
/// caller's exact judgement rejects. An envelope that wraps across the
/// antimeridian is held as the full longitude band, the one box an R-tree
/// object carries.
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
    /// No box bounds what the relation matches: clause 4.10 `disjoint` and a
    /// `near` with only a `minDistance` match away from the reference, where no
    /// box around it reaches, and a reference with no coordinates has no box.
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
        let Some(bounds) = great_circle_bounds(reference) else {
            return SubscriptionPlacement::Unboxed;
        };
        let rect = match georel {
            // A `minDistance` beside the `maxDistance` only narrows what the
            // maximum already bounds.
            GeoRel::Near {
                max_distance: Some(max_distance),
                ..
            } => NearEnvelope::around(bounds, *max_distance).covering_rect(),
            GeoRel::Near { max_distance: None, .. } | GeoRel::Disjoint => return SubscriptionPlacement::Unboxed,
            GeoRel::Within | GeoRel::Contains | GeoRel::Intersects | GeoRel::Equals | GeoRel::Overlaps => bounds,
        };
        SubscriptionPlacement::Boxed(SubEntry {
            subscription_id,
            envelope: AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y]),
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
