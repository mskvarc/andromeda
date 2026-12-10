//! The rectangles a bounded reach lies inside, and for a reference holding
//! line segments the pieces a box is tested against after them.
//!
//! A store tests a box against the rectangles alone: each is one more term
//! of its box test, so they are bounded in number, and every box meeting the
//! reach meets one of them. A test run in memory can afford the reference's
//! own pieces. The area relations need a geometry to share a point with the
//! reference on the plane, and a geometry's box holds that point, so a box
//! meeting no position's box, no polygon part's box and no segment holds no
//! geometry the relation can match. A rectangle cut along a segment holds
//! points beside it; the segment holds none.
//!
//! Each rectangle keeps the segments whose pieces it holds, and a box is
//! tested only against the segments of the rectangles it meets, so the test
//! grows with the segments near the box rather than with the whole reference.
//! The point a box shares with a segment lies on a piece the segment was cut
//! into, and the rectangle holding that piece holds the point with the reach
//! tolerance to spare: that rectangle meets the box and keeps the segment. A
//! segment is kept by one rectangle for each rectangle its pieces fall in, so
//! the cover holds as many segments as the reference has pieces however much
//! its rectangles overlap.

use crate::cover_budget::padded;
use geo::{Intersects, Line, Rect};

/// The rectangles whose union holds a reach, and the pieces of a reference
/// holding line segments.
#[derive(Debug, Clone, PartialEq)]
pub struct ReachCover {
    /// The rectangles whose union holds the reach, at most
    /// [`crate::cover_budget::COVER_RECTS_AT_MOST`] of them. None for a
    /// reference with no coordinates, which nothing meets.
    rects: Vec<Rect<f64>>,
    /// The pieces of an area relation's reference holding line segments, or
    /// `None` when the rectangles are the closest reading of the reach.
    pieces: Option<SegmentPieces>,
}

/// The pieces of a reference holding line segments, as the area relations
/// reach them.
#[derive(Debug, Clone, PartialEq)]
struct SegmentPieces {
    /// Rectangles holding the reference's positions and polygon parts, each
    /// pushed out by the reach tolerance, at most
    /// [`crate::cover_budget::COVER_RECTS_AT_MOST`] of them.
    boxes: Vec<Rect<f64>>,
    /// For each rectangle of the cover, in the cover's order, the
    /// reference's line segments one of whose pieces it is the first to hold,
    /// as written: the repair returns a line of two distinct positions
    /// unchanged. A segment cut into pieces held by several rectangles is
    /// kept by each of them.
    near: Vec<Vec<Line<f64>>>,
}

impl ReachCover {
    /// The reach the union of `rects` holds, read by its rectangles alone.
    pub(crate) const fn rectangles(rects: Vec<Rect<f64>>) -> ReachCover {
        ReachCover { rects, pieces: None }
    }

    /// The reach of an area relation against a reference: inside the union
    /// of `rects`, and meeting one of `boxes` (its positions and polygon
    /// parts) or one of its segments, which `near` gives for each of `rects`
    /// as the segments whose pieces it holds. With no segment, the rectangles
    /// are the closest reading.
    pub(crate) fn pieced(rects: Vec<Rect<f64>>, boxes: Vec<Rect<f64>>, near: Vec<Vec<Line<f64>>>) -> ReachCover {
        if near.iter().all(Vec::is_empty) {
            return ReachCover::rectangles(rects);
        }
        ReachCover {
            rects,
            pieces: Some(SegmentPieces { boxes, near }),
        }
    }

    /// The rectangles whose union holds the reach.
    #[must_use]
    pub fn rects(&self) -> &[Rect<f64>] {
        &self.rects
    }

    /// Whether a geometry whose planar box is `rect` can lie within the
    /// reach: the box meets one of the rectangles and, for a reference
    /// holding line segments, the box of one of its positions or polygon
    /// parts, or comes within the reach tolerance of one of the segments
    /// the rectangles it meets keep. Every box the reach's geometries can
    /// have passes; a box this refuses holds no geometry the relation can
    /// match.
    #[must_use]
    pub fn meets(&self, rect: &Rect<f64>) -> bool {
        let mut reached = self.reached(rect).peekable();
        reached.peek().is_some() && self.pieces.as_ref().is_none_or(|pieces| pieces.meet(rect, reached))
    }

    /// The indices of the rectangles `rect` meets, in the cover's order.
    fn reached<'c>(&'c self, rect: &'c Rect<f64>) -> impl Iterator<Item = usize> + 'c {
        self.rects
            .iter()
            .enumerate()
            .filter(move |(_, reached)| reached.intersects(rect))
            .map(|(index, _)| index)
    }
}

impl SegmentPieces {
    /// Whether `rect` meets one of the boxes, or one of the segments the
    /// `reached` rectangles keep once pushed out by the reach tolerance,
    /// which absorbs the rounding of a store reading the same positions.
    fn meet(&self, rect: &Rect<f64>, reached: impl Iterator<Item = usize>) -> bool {
        let widened = padded(*rect);
        self.boxes.iter().any(|held| held.intersects(rect)) || self.kept_by(reached).any(|segment| segment.intersects(&widened))
    }

    /// The segments the `reached` rectangles keep, a segment kept by two of
    /// them once for each.
    fn kept_by(&self, reached: impl Iterator<Item = usize>) -> impl Iterator<Item = &Line<f64>> {
        reached.filter_map(|index| self.near.get(index)).flatten()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        cover_budget::padded,
        geo_rel::GeoRel,
        great_circle_reach::REACH_TOLERANCE_DEGREES,
        planar::PlanarGeometry,
        positive_distance::PositiveDistance,
        reach_cover::ReachCover,
        reach_region::ReachRegion,
    };
    use geo::{Coord, Covers, Intersects, LineString, MultiLineString, MultiPoint, Point, Rect};
    use proptest::{collection::vec, prelude::*};
    use std::str::FromStr;

    /// The three segments of a route across a city.
    const ROUTE: [(f64, f64); 4] = [(17.10, 48.14), (17.13, 48.15), (17.16, 48.13), (17.19, 48.16)];

    fn cover(georel: &GeoRel, reference: geo::Geometry<f64>) -> ReachCover {
        match ReachRegion::of(georel, &PlanarGeometry::from(reference)) {
            ReachRegion::Cover(cover) => cover,
            ReachRegion::Whole | ReachRegion::Outside(_) => panic!("{georel} has a cover"),
        }
    }

    fn route() -> ReachCover {
        cover(&GeoRel::Intersects, geo::Geometry::LineString(LineString::from(ROUTE.to_vec())))
    }

    fn at(x: f64, y: f64) -> Rect<f64> {
        Rect::new(Coord { x, y }, Coord { x, y })
    }

    /// (17.1025, 48.1401) lies 0.0007 degrees south of the first segment,
    /// inside the rectangle cut along its first stretch, so the rectangles
    /// alone keep it.
    #[test]
    fn a_point_off_a_line_is_out_of_its_area_reach() {
        let beside = at(17.1025, 48.1401);
        let route = route();
        assert!(route.rects().iter().any(|rect| rect.intersects(&beside)), "{:?}", route.rects());
        assert!(!route.meets(&beside));
    }

    /// The middle of the first segment, moved by half the reach tolerance
    /// off the line, still meets the reach.
    #[test]
    fn a_point_on_a_line_meets_its_area_reach() {
        let route = route();
        assert!(route.meets(&at(17.115, 48.145)));
        assert!(route.meets(&at(17.115, 48.145 + REACH_TOLERANCE_DEGREES / 2.0)));
        assert!(route.meets(&at(ROUTE[3].0, ROUTE[3].1)));
    }

    #[test]
    fn a_point_beside_a_line_meets_the_reach_of_a_position_beside_it() {
        let point_and_line = geo::Geometry::GeometryCollection(geo::GeometryCollection::new_from(vec![
            geo::Geometry::LineString(LineString::from(ROUTE.to_vec())),
            geo::Geometry::Point(Point::new(17.115, 48.146)),
        ]));
        assert!(cover(&GeoRel::Within, point_and_line).meets(&at(17.115, 48.146)));
    }

    #[test]
    fn a_near_reach_keeps_every_box_its_rectangles_meet() {
        let near = GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str("100").expect("positive distance")),
            min_distance: None,
        };
        let reach = cover(&near, geo::Geometry::LineString(LineString::from(ROUTE.to_vec())));
        assert!(reach.meets(&at(17.115, 48.1455)));
    }

    #[test]
    fn a_reference_with_no_coordinates_meets_nothing() {
        let empty = cover(&GeoRel::Intersects, geo::Geometry::MultiPoint(MultiPoint::new(Vec::new())));
        assert!(!empty.meets(&Rect::new(Coord { x: -180.0, y: -90.0 }, Coord { x: 180.0, y: 90.0 })));
    }

    /// 1,000 segments zigzag ten degrees east, each 0.01 degree across. Their
    /// 1,000 piece boxes merge into 32 rectangles along the route, so a box
    /// on one segment meets one or two of them, which keep a few dozen.
    #[test]
    fn a_box_on_a_long_route_tests_only_the_segments_whose_pieces_the_rectangles_it_meets_hold() {
        let positions: Vec<(f64, f64)> = (0..=1_000_u32)
            .map(|step| (10.0 + f64::from(step) * 0.01, 48.0 + f64::from(step % 2) * 0.01))
            .collect();
        let line = LineString::from(positions);
        let segments: Vec<geo::Line<f64>> = line.lines().collect();
        let route = cover(&GeoRel::Intersects, geo::Geometry::LineString(line));
        let entry = at(15.005, 48.005);
        let pieces = route.pieces.as_ref().expect("a route has segments");
        let tested = pieces.kept_by(route.reached(&entry)).count();
        // A thousand segments outnumber the rectangles, so each is one piece,
        // and the first rectangle holding its padded box keeps it.
        let holder = |segment: &geo::Line<f64>| {
            route
                .rects()
                .iter()
                .position(|rect| rect.covers(&padded(Rect::new(segment.start, segment.end))))
        };
        let held: usize = route
            .rects()
            .iter()
            .enumerate()
            .filter(|(_, rect)| rect.intersects(&entry))
            .map(|(index, _)| segments.iter().filter(|segment| holder(segment) == Some(index)).count())
            .sum();
        assert_eq!(segments.len(), 1_000);
        assert!(segments.iter().all(|segment| holder(segment).is_some()));
        assert!(route.meets(&entry));
        assert_eq!(tested, held);
        assert!(tested < 100, "{tested} of 1,000 segments tested");
    }

    #[test]
    fn a_line_doubling_back_over_its_whole_box_keeps_each_segment_once() {
        let positions: Vec<(f64, f64)> = (0..=2_000_u32).map(|step| (f64::from(step % 100) * 0.1, f64::from(step % 50) * 0.1)).collect();
        let line = LineString::from(positions);
        let route = cover(&GeoRel::Intersects, geo::Geometry::LineString(line));
        let pieces = route.pieces.as_ref().expect("a line has segments");
        assert_eq!(pieces.near.iter().map(Vec::len).sum::<usize>(), 2_000);
    }

    /// Lines of one to three line strings, each of two to five positions,
    /// some repeated, inside a two degree square.
    fn lines() -> impl Strategy<Value = Vec<Vec<(f64, f64)>>> {
        let position = (0.0..2.0_f64, 0.0..2.0_f64).prop_map(|(x, y)| ((x * 64.0).round() / 64.0, (y * 64.0).round() / 64.0));
        vec(vec(position, 2..=5), 1..=3)
    }

    /// A box inside the two degree square, a point when its sides are zero.
    fn boxes() -> impl Strategy<Value = Rect<f64>> {
        (
            0.0..2.0_f64,
            0.0..2.0_f64,
            prop_oneof![Just(0.0), 0.0..0.5_f64],
            prop_oneof![Just(0.0), 0.0..0.5_f64],
        )
            .prop_map(|(x, y, width, height)| Rect::new(Coord { x, y }, Coord { x: x + width, y: y + height }))
    }

    proptest! {
        #[test]
        fn the_segment_test_keeps_every_box_the_line_crosses(lines in lines(), rect in boxes()) {
            let reference = MultiLineString::new(lines.into_iter().map(LineString::from).collect());
            let reach = cover(&GeoRel::Intersects, geo::Geometry::MultiLineString(reference.clone()));
            prop_assert!(!reference.intersects(&rect) || reach.meets(&rect), "{rect:?} crosses {reference:?}");
        }

        #[test]
        fn every_point_a_line_intersects_lies_in_a_kept_piece(lines in lines(), line in any::<prop::sample::Index>(), segment in any::<prop::sample::Index>(), along in 0.0..=1.0_f64) {
            let reference = MultiLineString::new(lines.into_iter().map(LineString::from).collect());
            let reach = cover(&GeoRel::Intersects, geo::Geometry::MultiLineString(reference.clone()));
            let written = line.get(&reference.0);
            let segments: Vec<geo::Line<f64>> = written.lines().collect();
            let chosen = segment.get(&segments);
            let point = Coord {
                x: chosen.start.x + (chosen.end.x - chosen.start.x) * along,
                y: chosen.start.y + (chosen.end.y - chosen.start.y) * along,
            };
            prop_assert!(reach.meets(&at(point.x, point.y)), "{point:?} on {chosen:?}");
        }
    }
}
