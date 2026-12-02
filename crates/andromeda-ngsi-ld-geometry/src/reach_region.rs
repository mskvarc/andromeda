//! The region a geo-query's relation can reach around its reference: the one
//! place that decides which geometries a spatial index or a box test may
//! leave out (clause 4.10).
//!
//! An index or a box test may hand the exact relation more candidates than
//! match, never fewer, so a region only ever covers. Every geometry the
//! relation can match has a box meeting the region; whether it matches is the
//! exact relation's to decide. Each consumer converts the region into its own
//! form (an R-tree's boxes, a store's box test, a subscription's one box) and
//! decides nothing about the relation itself. A consumer that tests each box
//! in memory reads a cover by its pieces as well ([`ReachCover::meets`]),
//! which leaves out the boxes beside a reference's lines that its rectangles
//! still hold. A page sorted by distance from an `orderFrom` position and
//! narrowed to a horizon around it reads the part of the reach within that
//! horizon ([`ReachRegion::within_horizon`]).

use crate::{
    cover_budget::union,
    disjoint_exclusion::disjoint_exclusion,
    distance_horizon::DistanceHorizon,
    geo_rel::GeoRel,
    horizon_lens::HorizonLens,
    near_exclusion::near_exclusion,
    planar::PlanarGeometry,
    reach_cover::ReachCover,
    reference_cover::{area_cover, near_cover},
};
use geo::{Coord, Rect};
use std::borrow::Cow;

/// Where every geometry a relation against a reference can match lies.
#[derive(Debug, Clone, PartialEq)]
pub enum ReachRegion {
    /// Anywhere: no box bounds what the relation matches. `disjoint` against a
    /// reference with no inside it can exclude, and a `near` naming no
    /// distance.
    Whole,
    /// Inside the union of the cover's rectangles, at most
    /// [`crate::cover_budget::COVER_RECTS_AT_MOST`] of them, and for an area
    /// relation against a reference holding line segments, meeting one of
    /// its pieces. No rectangle for a reference with no coordinates, which
    /// nothing meets.
    Cover(ReachCover),
    /// Anywhere but strictly inside this rectangle, where no geometry can
    /// match: a geometry whose box lies inside it holds a point inside the
    /// reference (`disjoint`), or one closer to it than the minimum distance
    /// (`near` with a `minDistance` alone).
    Outside(Rect<f64>),
}

impl ReachRegion {
    /// The region `georel` against `reference` can reach.
    ///
    /// The area relations (`within`, `contains`, `intersects`, `equals` and
    /// `overlaps`) need the geometries to share a point, so they reach the
    /// reference itself, piece by piece. `near` with a `maxDistance` reaches
    /// what lies within that distance of the reference, measured along
    /// great-circle edges on the WGS 84 spheroid; a `minDistance` beside it
    /// only narrows what the maximum already bounds. `near` with a
    /// `minDistance` alone reaches everything outside a box around one of the
    /// reference's positions, and `disjoint` everything outside a box inside
    /// one of its polygon parts.
    #[must_use]
    pub fn of(georel: &GeoRel, reference: &PlanarGeometry) -> ReachRegion {
        match georel {
            GeoRel::Within | GeoRel::Contains | GeoRel::Intersects | GeoRel::Equals | GeoRel::Overlaps => ReachRegion::Cover(area_cover(reference)),
            GeoRel::Near {
                max_distance: Some(max_distance),
                ..
            } => ReachRegion::Cover(near_cover(reference, max_distance.metres())),
            GeoRel::Near {
                max_distance: None,
                min_distance: Some(min_distance),
            } => near_exclusion(reference, *min_distance).map_or(ReachRegion::Whole, ReachRegion::Outside),
            GeoRel::Disjoint => disjoint_exclusion(reference).map_or(ReachRegion::Whole, ReachRegion::Outside),
            GeoRel::Near {
                max_distance: None,
                min_distance: None,
            } => ReachRegion::Whole,
        }
    }

    /// The region within `horizon` of `reference`, the distance measured on a
    /// sphere whose radius is at least the WGS 84 semi-minor axis, as clause
    /// 4.23.1 sorts by distance.
    ///
    /// Such a sphere turns a distance through no larger an angle than the
    /// spheroid's smallest radius of curvature does, so the cover `near`
    /// reaches for the spheroid holds for it too.
    #[must_use]
    pub fn near(reference: &PlanarGeometry, horizon: DistanceHorizon) -> ReachRegion {
        ReachRegion::Cover(near_cover(reference, horizon.metres()))
    }

    /// The region of the geometries that meet `georel` against `reference`
    /// and have a point within `horizon` of `origin`, the distance measured
    /// on a sphere whose radius is at least the WGS 84 semi-minor axis, as
    /// clause 4.23.1 sorts by distance: the meet of the rectangle the reach
    /// lies in and the rectangle the horizon's region lies in, cut into cells
    /// that keep the lens where the two regions meet, beside thin rectangles
    /// that a box spanning two dropped cells crosses.
    /// Every such geometry has a box meeting one of its at most fourteen
    /// rectangles.
    ///
    /// `None` where no lens is cut: `origin` is not one point, the reach or
    /// the horizon's region takes more than one rectangle or one spanning
    /// every longitude, as across the antimeridian or with a pole within
    /// reach, or the two rectangles do not meet. A consumer then tests the
    /// reach ([`ReachRegion::of`]) and the horizon ([`ReachRegion::near`])
    /// each on its own.
    #[must_use]
    pub fn within_horizon(georel: &GeoRel, reference: &PlanarGeometry, origin: &PlanarGeometry, horizon: DistanceHorizon) -> Option<ReachRegion> {
        HorizonLens::of(georel, reference, origin, horizon).map(|lens| ReachRegion::Cover(ReachCover::rectangles(lens.rects())))
    }

    /// The rectangles whose union is the region, `None` for
    /// [`ReachRegion::Whole`], which no rectangle bounds.
    ///
    /// The outside of an exclusion is the four closed strips around it: west
    /// and east of it over every latitude, south and north of it between them.
    /// A box strictly inside the exclusion meets none of them, and every other
    /// box meets one.
    #[must_use]
    pub fn rects(&self) -> Option<Cow<'_, [Rect<f64>]>> {
        match self {
            ReachRegion::Whole => None,
            ReachRegion::Cover(cover) => Some(Cow::Borrowed(cover.rects())),
            ReachRegion::Outside(exclusion) => Some(Cow::Owned(strips_around(exclusion).to_vec())),
        }
    }

    /// One rectangle holding the whole region, for a consumer that files a
    /// single box per object, or `None` when no rectangle short of the whole
    /// plane holds it: [`ReachRegion::Whole`], the outside of an exclusion,
    /// and a reference with no coordinates.
    #[must_use]
    pub fn covering_rect(&self) -> Option<Rect<f64>> {
        match self {
            ReachRegion::Cover(cover) => cover.rects().iter().copied().reduce(union),
            ReachRegion::Whole | ReachRegion::Outside(_) => None,
        }
    }
}

/// The four closed strips around `exclusion` that together hold every point
/// of the longitude/latitude plane not strictly inside it.
fn strips_around(exclusion: &Rect<f64>) -> [Rect<f64>; 4] {
    let corner = |x: f64, y: f64| Coord { x, y };
    let (west, south, east, north) = (exclusion.min().x, exclusion.min().y, exclusion.max().x, exclusion.max().y);
    [
        Rect::new(corner(-180.0, -90.0), corner(west, 90.0)),
        Rect::new(corner(east, -90.0), corner(180.0, 90.0)),
        Rect::new(corner(west, -90.0), corner(east, south)),
        Rect::new(corner(west, north), corner(east, 90.0)),
    ]
}

#[cfg(test)]
mod tests {
    use crate::{cover_budget::COVER_RECTS_AT_MOST, geo_rel::GeoRel, planar::PlanarGeometry, positive_distance::PositiveDistance, reach_region::ReachRegion};
    use geo::{Coord, Destination, Geodesic, Haversine, InterpolatePoint, LineString, MultiPoint, MultiPolygon, Point, Polygon, Rect};
    use pretty_assertions::assert_eq;
    use proptest::{collection::vec, prelude::*};
    use std::str::FromStr;

    fn near(metres: &str) -> GeoRel {
        GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str(metres).expect("positive distance")),
            min_distance: None,
        }
    }

    fn line(positions: &[(f64, f64)]) -> PlanarGeometry {
        PlanarGeometry::from(geo::Geometry::LineString(LineString::from(positions.to_vec())))
    }

    fn square(west: f64, south: f64, side: f64) -> Polygon<f64> {
        Polygon::new(
            LineString::from(vec![
                (west, south),
                (west + side, south),
                (west + side, south + side),
                (west, south + side),
                (west, south),
            ]),
            Vec::new(),
        )
    }

    fn rects(region: &ReachRegion) -> Vec<Rect<f64>> {
        region.rects().expect("a bounded region").to_vec()
    }

    /// Whether one of `rects` holds the position, its longitude read in
    /// [-180, 180].
    fn held(rects: &[Rect<f64>], position: Coord<f64>) -> bool {
        let longitude = (position.x + 540.0).rem_euclid(360.0) - 180.0;
        rects
            .iter()
            .any(|rect| rect.min().x <= longitude && longitude <= rect.max().x && rect.min().y <= position.y && position.y <= rect.max().y)
    }

    #[test]
    fn a_point_reaches_its_own_padded_box_for_the_area_relations() {
        let point = PlanarGeometry::from(geo::Geometry::Point(Point::new(13.4, 52.52)));
        assert_eq!(
            rects(&ReachRegion::of(&GeoRel::Within, &point)),
            vec![Rect::new((13.4 - 1e-6, 52.52 - 1e-6), (13.4 + 1e-6, 52.52 + 1e-6))]
        );
    }

    /// One box around the segment holds 0.01 square degrees; 32 pieces of a
    /// thirty-second each hold a thirty-second of that between them.
    #[test]
    fn a_diagonal_line_is_covered_by_boxes_along_it() {
        let covered = rects(&ReachRegion::of(&GeoRel::Intersects, &line(&[(0.0, 0.0), (0.1, 0.1)])));
        assert_eq!(covered.len(), 32);
        let area: f64 = covered.iter().map(|rect| rect.width() * rect.height()).sum();
        assert!(area <= 0.01 / 16.0, "{area}");
        for step in 0..=1000_u32 {
            let along = 0.1 * f64::from(step) / 1000.0;
            assert!(held(&covered, Coord { x: along, y: along }), "{along}");
        }
    }

    #[test]
    fn a_two_part_multipolygon_is_covered_by_one_box_per_part() {
        let parts = PlanarGeometry::from(geo::Geometry::MultiPolygon(MultiPolygon::new(vec![
            square(0.0, 0.0, 1.0),
            square(10.0, 10.0, 1.0),
        ])));
        assert_eq!(
            rects(&ReachRegion::of(&GeoRel::Within, &parts)),
            vec![
                Rect::new((-1e-6, -1e-6), (1.0 + 1e-6, 1.0 + 1e-6)),
                Rect::new((10.0 - 1e-6, 10.0 - 1e-6), (11.0 + 1e-6, 11.0 + 1e-6)),
            ]
        );
    }

    /// The tiles of a square, each from `(columns[i], rows[j])` to
    /// `(columns[i + 1], rows[j + 1])`, but for those `left_out` names by
    /// column and row.
    fn tiling(columns: &[f64], rows: &[f64], left_out: &[(usize, usize)]) -> PlanarGeometry {
        let tiles = columns
            .windows(2)
            .enumerate()
            .flat_map(|(column, west_east)| {
                rows.windows(2)
                    .enumerate()
                    .filter(move |(row, _)| !left_out.contains(&(column, *row)))
                    .map(move |(_, south_north)| {
                        Polygon::new(
                            LineString::from(vec![
                                (west_east[0], south_north[0]),
                                (west_east[1], south_north[0]),
                                (west_east[1], south_north[1]),
                                (west_east[0], south_north[1]),
                                (west_east[0], south_north[0]),
                            ]),
                            Vec::new(),
                        )
                    })
            })
            .collect();
        PlanarGeometry::from(geo::Geometry::MultiPolygon(MultiPolygon::new(tiles)))
    }

    /// Of 24 tiles around a missing centre tile, all sharing their edges, the
    /// repair keeps the outer ring and the missing centre, which lies in no
    /// tile, and drops the eight tiles around it: Point(14.025 46.025) matches
    /// the store's `within`, `intersects` and `near` at no distance.
    #[test]
    fn a_ring_of_tiles_sharing_their_edges_is_covered_with_its_missing_centre() {
        let cuts: Vec<f64> = (0..=5_u32).map(|step| f64::from(step) * 0.01).collect();
        let ring = tiling(
            &cuts.iter().map(|cut| 14.0 + cut).collect::<Vec<_>>(),
            &cuts.iter().map(|cut| 46.0 + cut).collect::<Vec<_>>(),
            &[(2, 2)],
        );
        for georel in [GeoRel::Within, GeoRel::Intersects, near("100")] {
            let covered = rects(&ReachRegion::of(&georel, &ring));
            assert!(held(&covered, Coord { x: 14.025, y: 46.025 }), "{georel}: {covered:?}");
        }
        assert_eq!(ReachRegion::of(&GeoRel::Disjoint, &ring), ReachRegion::Whole);
    }

    /// The centre tile of nine sharing their edges is dropped by the repair,
    /// and the box test must still hand both its points to the relation.
    #[test]
    fn a_tiling_sharing_its_edges_is_covered_with_its_dropped_centre() {
        let tiles = tiling(&[14.00, 14.01, 14.03, 14.04], &[46.00, 46.01, 46.03, 46.04], &[]);
        for georel in [GeoRel::Within, GeoRel::Intersects, near("100")] {
            let covered = rects(&ReachRegion::of(&georel, &tiles));
            for position in [Coord { x: 14.02, y: 46.02 }, Coord { x: 14.0105, y: 46.02 }] {
                assert!(held(&covered, position), "{georel}: {position:?} escapes {covered:?}");
            }
        }
    }

    #[test]
    fn a_thousand_vertex_line_stays_within_the_budget() {
        let positions: Vec<(f64, f64)> = (0..1000_u32)
            .map(|step| {
                let at = f64::from(step) * 0.001;
                (at, (at * 40.0).sin() * 0.01)
            })
            .collect();
        for georel in [GeoRel::Intersects, near("50")] {
            let covered = rects(&ReachRegion::of(&georel, &line(&positions)));
            assert!(covered.len() <= COVER_RECTS_AT_MOST, "{georel}: {}", covered.len());
            for (longitude, latitude) in &positions {
                assert!(held(&covered, Coord { x: *longitude, y: *latitude }), "{georel}: ({longitude}, {latitude})");
            }
        }
    }

    /// The far end lies 0.0001 degrees short of the antimeridian, 11 m, so
    /// 300 m around it reaches past the seam: (-179.9995, 0.001) lies 129 m
    /// from it.
    #[test]
    fn a_near_cover_across_the_antimeridian_splits_each_piece() {
        let covered = rects(&ReachRegion::of(&near("300"), &line(&[(179.998, 0.0), (179.9999, 0.0)])));
        assert!(held(&covered, Coord { x: 179.9995, y: 0.001 }), "{covered:?}");
        assert!(held(&covered, Coord { x: -179.9995, y: 0.001 }), "{covered:?}");
        assert!(covered.iter().all(|rect| rect.min().x >= -180.0 && rect.max().x <= 180.0), "{covered:?}");
    }

    #[test]
    fn a_reference_with_no_coordinates_reaches_nothing() {
        let empty = PlanarGeometry::from(geo::Geometry::MultiPoint(MultiPoint::new(Vec::new())));
        for georel in [GeoRel::Within, near("100")] {
            let region = ReachRegion::of(&georel, &empty);
            assert_eq!(rects(&region), Vec::new());
            assert_eq!(region.covering_rect(), None);
        }
    }

    #[test]
    fn the_covering_rect_holds_every_rect_of_the_region() {
        let parts = PlanarGeometry::from(geo::Geometry::MultiPolygon(MultiPolygon::new(vec![
            square(0.0, 0.0, 1.0),
            square(10.0, 10.0, 1.0),
        ])));
        assert_eq!(
            ReachRegion::of(&GeoRel::Within, &parts).covering_rect(),
            Some(Rect::new((-1e-6, -1e-6), (11.0 + 1e-6, 11.0 + 1e-6)))
        );
    }

    /// A line of two to five positions inside a 0.2 degree box.
    fn lines() -> impl Strategy<Value = Vec<(f64, f64)>> {
        (-179.7..179.7_f64, -70.0..70.0_f64).prop_flat_map(|(west, south)| vec((west..west + 0.2, south..south + 0.2), 2..=5))
    }

    proptest! {
        #[test]
        fn near_along_a_line_covers_every_point_within_the_distance(
            positions in lines(),
            metres in 1.0..5000.0_f64,
            edge in any::<prop::sample::Index>(),
            along in 0.0..=1.0_f64,
            bearing in 0.0..360.0_f64,
            reach in 0.0..=1.0_f64,
        ) {
            let georel = near(&format!("{metres}"));
            let covered = rects(&ReachRegion::of(&georel, &line(&positions)));
            let start = edge.index(positions.len() - 1);
            let (from, to) = (positions[start], positions[start + 1]);
            let on_edge = Haversine.point_at_ratio_between(Point::new(from.0, from.1), Point::new(to.0, to.1), along);
            let reached = Geodesic.destination(on_edge, bearing, metres * reach);
            prop_assert!(held(&covered, reached.0), "{reached:?} from {on_edge:?} escapes {covered:?}");
        }

        #[test]
        fn the_area_cover_holds_every_point_of_the_reference(
            shape in 0..4_u8,
            positions in vec((-170.0..170.0_f64, -80.0..80.0_f64), 2..12),
            sides in vec(0.001..5.0_f64, 1..4),
        ) {
            let reference = match shape {
                0 => geo::Geometry::LineString(LineString::from(positions)),
                1 => geo::Geometry::MultiPoint(MultiPoint::from(positions)),
                2 => geo::Geometry::Polygon(square(positions[0].0, positions[0].1, sides[0])),
                _ => geo::Geometry::MultiPolygon(MultiPolygon::new(
                    positions.iter().zip(&sides).map(|(corner, side)| square(corner.0, corner.1, *side)).collect(),
                )),
            };
            let region = ReachRegion::of(&GeoRel::Intersects, &PlanarGeometry::from(reference.clone()));
            let ReachRegion::Cover(cover) = &region else {
                panic!("an area relation has a cover");
            };
            let covered = rects(&region);
            prop_assert!(covered.len() <= COVER_RECTS_AT_MOST);
            for segment in geo::CoordsIter::coords_iter(&reference).zip(geo::CoordsIter::coords_iter(&reference).skip(1)) {
                for step in 0..=100_u32 {
                    let ratio = f64::from(step) / 100.0;
                    let point = Coord {
                        x: segment.0.x + (segment.1.x - segment.0.x) * ratio,
                        y: segment.0.y + (segment.1.y - segment.0.y) * ratio,
                    };
                    let on_reference = match shape {
                        1 => step == 0,
                        _ => geo::Intersects::intersects(&reference, &point),
                    };
                    prop_assert!(!on_reference || held(&covered, point), "{point:?} escapes {covered:?}");
                    prop_assert!(!on_reference || cover.meets(&Rect::new(point, point)), "{point:?} escapes the pieces of {cover:?}");
                }
            }
        }
    }
}
