//! The region of a partition a `georel` can reach, as R-tree boxes: every
//! entry whose box misses it is ruled out, and every other is a candidate the
//! store decides.
//!
//! The region is [`ReachRegion`]'s, which decides it for every relation; this
//! module only converts its rectangles into the boxes a partition is searched
//! by, and keeps its cover to test each entry the boxes find against the
//! reference's pieces.

use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, planar::PlanarGeometry, reach_cover::ReachCover, reach_region::ReachRegion};
use geo::{Coord, Rect};
use rstar::{AABB, Envelope};
use smallvec::SmallVec;

/// The entries of a partition a relation leaves for the store to decide:
/// those whose box meets one of the reach's boxes and, for a cover, the
/// cover's pieces.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Reach {
    /// One box holding every box of the reach, which an entry's box is tested
    /// against first; `None` when the reach has no box and meets nothing.
    covering: Option<AABB<[f64; 2]>>,
    /// The boxes of the reach.
    boxes: SmallVec<[AABB<[f64; 2]>; 4]>,
    /// The cover the boxes were read from, which an entry's box meeting one
    /// of them must meet too; `None` when the boxes are the whole region.
    cover: Option<ReachCover>,
}

impl Reach {
    /// The boxes the region `georel` against `reference` can reach, or `None`
    /// when no box bounds it and the index should not narrow at all.
    ///
    /// Declining lets the store evaluate the relation over its own rows
    /// rather than bind every entry of the partition and re-check each.
    pub(crate) fn of(georel: &GeoRel, reference: &PlanarGeometry) -> Option<Reach> {
        let region = ReachRegion::of(georel, reference);
        let boxes = Reach::over(
            region
                .rects()?
                .iter()
                .map(|rect| AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y])),
        );
        let cover = match region {
            ReachRegion::Cover(cover) => Some(cover),
            ReachRegion::Whole | ReachRegion::Outside(_) => None,
        };
        Some(Reach { cover, ..boxes })
    }

    /// The reach of `boxes`.
    pub(crate) fn over(boxes: impl IntoIterator<Item = AABB<[f64; 2]>>) -> Reach {
        let boxes: SmallVec<[AABB<[f64; 2]>; 4]> = boxes.into_iter().collect();
        let covering = boxes.iter().copied().reduce(|covering, reached| covering.merged(&reached));
        Reach { covering, boxes, cover: None }
    }

    /// The boxes of the reach, in the region's order.
    pub(crate) fn boxes(&self) -> &[AABB<[f64; 2]>] {
        &self.boxes
    }

    /// Whether an entry whose box is `envelope` lies within reach.
    pub(crate) fn meets(&self, envelope: &AABB<[f64; 2]>) -> bool {
        self.covering.is_some_and(|covering| covering.intersects(envelope))
            && match &self.cover {
                Some(cover) => cover.meets(&rect_of(envelope)),
                None => self.boxes.iter().any(|reached| reached.intersects(envelope)),
            }
    }
}

/// The rectangle of an R-tree box.
fn rect_of(envelope: &AABB<[f64; 2]>) -> Rect<f64> {
    let ([west, south], [east, north]) = (envelope.lower(), envelope.upper());
    Rect::new(Coord { x: west, y: south }, Coord { x: east, y: north })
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

    #[test]
    fn a_reach_with_no_box_meets_nothing() {
        let reach = Reach::over([]);
        assert!(!reach.meets(&AABB::from_point([0.0, 0.0])));
        assert_eq!(reach.boxes(), []);
    }
}
