//! The region of a partition a `georel` can reach: every entry whose box
//! misses it is ruled out, and every other is a candidate the store decides.
//!
//! The R-tree can only rule out entries whose box misses a region the relation
//! can reach, which is sound for the relations that need the geometries to
//! meet and for `near` up to a `maxDistance`, and unsound for the ones that
//! match away from the reference.

use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, near_envelope::NearEnvelope, planar::PlanarGeometry};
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
            // great-circle edges on the spheroid. The store judges the
            // reference as `ST_MakeValid` repairs it, so the envelope covers
            // every point within reach of that repair.
            GeoRel::Near {
                max_distance: Some(max_distance),
                ..
            } => Some(
                NearEnvelope::around_reference(reference, *max_distance).map_or(Reach::WholePartition, |envelope| {
                    Reach::Boxes(
                        envelope
                            .rects()
                            .iter()
                            .map(|rect| AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y]))
                            .collect(),
                    )
                }),
            ),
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

#[cfg(test)]
mod tests {
    use crate::entity::reach::Reach;
    use andromeda_ngsi_ld_geometry::{
        form::{GeometryForm, PolygonRings},
        geo_rel::GeoRel,
        linear_ring::LinearRing,
        planar::PlanarGeometry,
        position::Position,
        positive_distance::PositiveDistance,
    };
    use rstar::AABB;
    use std::str::FromStr;

    /// `ST_MakeValid` nodes the bowtie at (0, -60), and the great-circle arc
    /// of its repaired edge to (-170, -70) reaches its southernmost point at
    /// (-86.142, -87.772), far south of every written edge.
    #[test]
    fn a_near_reach_of_a_self_crossing_reference_meets_the_arcs_of_its_repair() {
        let ring = [(-170.0, -50.0), (170.0, -70.0), (170.0, -50.0), (-170.0, -70.0), (-170.0, -50.0)]
            .map(|(longitude, latitude)| Position::try_new(longitude, latitude, None).expect("a test position lies on the CRS84 axes"));
        let bowtie = GeometryForm::Polygon(PolygonRings::new(vec![LinearRing::try_new(ring.to_vec()).expect("a closed test ring")]));
        let near = GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str("1000").expect("positive distance")),
            min_distance: None,
        };
        let reach = Reach::of(&near, &PlanarGeometry::project(&bowtie)).expect("near with a maximum has a reach");
        assert!(reach.meets(&AABB::from_point([-86.142_4, -87.772])), "{reach:?}");
    }
}
