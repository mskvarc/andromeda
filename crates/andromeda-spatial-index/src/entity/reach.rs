//! The region of a partition a `georel` can reach: every entry whose box
//! misses it is ruled out, and every other is a candidate the store decides.
//!
//! The R-tree can only rule out entries whose box misses a region the relation
//! can reach, which is sound for the relations that need the geometries to
//! meet and for `near` up to a `maxDistance`, and unsound for the ones that
//! match away from the reference.

use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, great_circle::great_circle_bounds, near_envelope::NearEnvelope, planar::PlanarGeometry};
use rstar::{AABB, Envelope};
use smallvec::{SmallVec, smallvec};

/// Which entries of a partition a relation leaves for the store to decide.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Reach {
    /// Every entry, for a reference with no region.
    WholePartition,
    /// The entries whose box meets one of these: one box, or one on each side
    /// of the antimeridian.
    Boxes(SmallVec<[AABB<[f64; 2]>; 2]>),
}

impl Reach {
    /// The region `georel` against `reference` can reach, or `None` when no
    /// envelope bounds it and the index should not narrow at all.
    ///
    /// A reference with no coordinates has no region, so every entry is a
    /// candidate.
    pub(crate) fn of(georel: &GeoRel, reference: &PlanarGeometry) -> Option<Reach> {
        match georel {
            // `disjoint` matches entries anywhere outside the reference, and a
            // `minDistance` alone entries arbitrarily far from it, so no
            // envelope bounds either, and every entry of the partition would
            // be a candidate the store has to bind and re-check. Declining
            // lets the store evaluate the relation over its own rows instead.
            GeoRel::Disjoint | GeoRel::Near { max_distance: None, .. } => None,
            // Clause 4.10 `near` with a `maxDistance` reaches only what lies
            // within that distance of the reference, measured along
            // great-circle edges on the spheroid; the envelope covers all of
            // it.
            GeoRel::Near {
                max_distance: Some(max_distance),
                ..
            } => Some(great_circle_bounds(reference).map_or(Reach::WholePartition, |bounds| {
                Reach::Boxes(
                    NearEnvelope::around(bounds, *max_distance)
                        .rects()
                        .iter()
                        .map(|rect| AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y]))
                        .collect(),
                )
            })),
            GeoRel::Within | GeoRel::Contains | GeoRel::Intersects | GeoRel::Equals | GeoRel::Overlaps => {
                Some(reference.bounding_rect().map_or(Reach::WholePartition, |rect| {
                    Reach::Boxes(smallvec![AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y])])
                }))
            }
        }
    }

    /// Whether an entry whose box is `envelope` lies within reach.
    pub(crate) fn meets(&self, envelope: &AABB<[f64; 2]>) -> bool {
        match self {
            Reach::WholePartition => true,
            Reach::Boxes(boxes) => boxes.iter().any(|reached| reached.intersects(envelope)),
        }
    }
}
