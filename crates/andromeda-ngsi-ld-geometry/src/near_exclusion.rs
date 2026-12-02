//! The box a `near` with a `minDistance` alone matches nothing inside
//! (clause 4.10).
//!
//! Such a relation matches a geometry at least the distance from the
//! reference, measured on the WGS 84 spheroid. Every point of the box lies
//! closer than that to one of the reference's positions, which the repaired
//! reference a store measures from keeps, so a geometry whose box lies inside
//! it holds a point closer than the distance and cannot match.

use crate::{planar::PlanarGeometry, positive_distance::PositiveDistance};
use geo::{Coord, CoordsIter, Rect};
use std::f64::consts::SQRT_2;

/// The largest radius of curvature of the WGS 84 ellipsoid, in metres: the
/// meridional and prime-vertical radius at a pole, `a^2 / b`, rounded up.
///
/// Along a path whose latitude changes by `dφ` and longitude by `dλ`, the
/// spheroid measures at most `sqrt((R dφ)^2 + (R cos φ dλ)^2)` with this `R`,
/// since neither radius of curvature exceeds it.
const WGS84_MAX_RADIUS_OF_CURVATURE_M: f64 = 6_399_593.626;

/// How much of the minimum distance a point inside the box may lie from the
/// position it is built around: short of all of it, so a point on the box's
/// corner stays strictly closer than the distance.
const DISTANCE_SHARE: f64 = 0.99;

/// The box around one of `reference`'s positions every point of which lies
/// closer than `min_distance` to it, the largest such box of any position, or
/// `None` for a reference with no position.
pub(crate) fn near_exclusion(reference: &PlanarGeometry, min_distance: PositiveDistance) -> Option<Rect<f64>> {
    reference
        .as_geo()
        .coords_iter()
        .map(|position| exclusion_around(position, min_distance.metres()))
        .max_by(|left, right| (left.width() * left.height()).total_cmp(&(right.width() * right.height())))
}

/// The box around `position` whose every point lies within
/// [`DISTANCE_SHARE`] of `metres` of it.
///
/// Its half-height is that share over `sqrt(2)` as an angle of
/// [`WGS84_MAX_RADIUS_OF_CURVATURE_M`], and its half-width the same over the
/// cosine of the box's latitude nearest the equator, the latitude at which a
/// degree of longitude is longest. The path from `position` to a point inside
/// that runs straight in longitude and latitude keeps inside the box, so the
/// spheroid measures it at most `sqrt(2)` times either half, the share of
/// `metres`. The box is cut at the poles and at the antimeridian, which only
/// shrinks it.
fn exclusion_around(position: Coord<f64>, metres: f64) -> Rect<f64> {
    let half_height = (DISTANCE_SHARE * metres / SQRT_2 / WGS84_MAX_RADIUS_OF_CURVATURE_M).to_degrees();
    let south = (position.y - half_height).max(-90.0);
    let north = (position.y + half_height).min(90.0);
    let nearest_equator = if south <= 0.0 && north >= 0.0 { 0.0 } else { south.abs().min(north.abs()) };
    let half_width = half_height / nearest_equator.to_radians().cos();
    Rect::new(
        Coord {
            x: (position.x - half_width).max(-180.0),
            y: south,
        },
        Coord {
            x: (position.x + half_width).min(180.0),
            y: north,
        },
    )
}

#[cfg(test)]
mod tests {
    use crate::{geo_rel::GeoRel, planar::PlanarGeometry, positive_distance::PositiveDistance, reach_region::ReachRegion};
    use geo::{Distance, Geodesic, LineString, Point};
    use proptest::prelude::*;
    use std::str::FromStr;

    fn beyond(metres: f64) -> GeoRel {
        GeoRel::Near {
            max_distance: None,
            min_distance: Some(PositiveDistance::from_str(&format!("{metres}")).expect("positive distance")),
        }
    }

    proptest! {
        #[test]
        fn an_unbounded_near_exclusion_holds_only_closer_points(
            longitude in -179.0..179.0_f64,
            latitude in -75.0..75.0_f64,
            metres in 10.0..50_000.0_f64,
            across in 0.0..=1.0_f64,
            up in 0.0..=1.0_f64,
        ) {
            let reference = Point::new(longitude, latitude);
            let ReachRegion::Outside(exclusion) = ReachRegion::of(&beyond(metres), &PlanarGeometry::from(geo::Geometry::Point(reference))) else {
                panic!("a minimum distance alone excludes a box around the reference");
            };
            let inside = Point::new(
                exclusion.min().x + exclusion.width() * across,
                exclusion.min().y + exclusion.height() * up,
            );
            let distance = Geodesic.distance(reference, inside);
            prop_assert!(distance < metres, "{inside:?} lies {distance} m from {reference:?}");
        }
    }

    /// A degree of longitude is shortest far from the equator, so the box of
    /// a given ground width spans most degrees around the position farthest
    /// from it, and a box test reads its degrees.
    #[test]
    fn the_exclusion_spans_the_most_degrees_of_any_position() {
        let reference = PlanarGeometry::from(geo::Geometry::LineString(LineString::from(vec![(10.0, 40.0), (10.0, 5.0), (10.0, 60.0)])));
        let ReachRegion::Outside(exclusion) = ReachRegion::of(&beyond(1000.0), &reference) else {
            panic!("a minimum distance alone excludes a box");
        };
        assert!(exclusion.min().y < 60.0 && exclusion.max().y > 60.0, "{exclusion:?}");
    }
}
