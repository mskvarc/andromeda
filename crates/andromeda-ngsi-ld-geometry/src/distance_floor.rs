//! A lower bound of how far every point of a longitude/latitude rectangle
//! lies from a position, on each measure a geo-query or a distance ordering
//! takes: the sphere clause 4.23.1 sorts by, whose radius is at least the
//! WGS 84 semi-minor axis, and the WGS 84 spheroid clause 4.10 `near` is
//! measured on.
//!
//! The bound is the least central angle between the position and the
//! rectangle, both read as points of the unit sphere at the latitude and
//! longitude written, times [`WGS84_MIN_RADIUS_OF_CURVATURE_M`]. On the unit
//! sphere a path is as long as the integral of
//! `sqrt(dlat^2 + cos^2(lat) dlon^2)`. On a sphere of radius `R` it is `R`
//! times that, and on the spheroid the integral of
//! `sqrt(M^2 dlat^2 + N^2 cos^2(lat) dlon^2)`, `M` and `N` its meridional and
//! prime-vertical radii of curvature. `R`, `M` and `N` are each at least the
//! smallest radius of curvature, so every path between two positions, the
//! shortest included, is at least that radius times its length on the unit
//! sphere, which is no less than the central angle between them.
//!
//! The angle from a position outside the rectangle is least on its boundary,
//! since the angle from a position has no other local minimum on the sphere.
//! Along a parallel edge it is least where the position's meridian crosses
//! the edge, else at a corner; along a meridian edge it is least where the
//! great circle through the position perpendicular to that meridian meets it,
//! else at a corner. The bound takes the least of those points' distances and
//! subtracts [`FLOOR_SLACK_METRES`].

use crate::near_envelope::WGS84_MIN_RADIUS_OF_CURVATURE_M;
use geo::{Coord, Distance, HaversineMeasure, Point, Rect};

/// How much the bound leaves below the least distance it measures, in
/// metres: the haversine formula and `PostGIS`'s own measures each round by
/// well under a micrometre at any distance on the earth, so a millimetre
/// keeps the bound below every distance a store measures for a point of the
/// rectangle.
pub(crate) const FLOOR_SLACK_METRES: f64 = 1e-3;

/// The sphere of the smallest WGS 84 radius of curvature, on which a central
/// angle measures the bound.
const SMALLEST_SPHERE: HaversineMeasure = HaversineMeasure::new(WGS84_MIN_RADIUS_OF_CURVATURE_M);

/// At most the distance, in metres, from `position` to any point of `rect`,
/// on a sphere of radius at least the WGS 84 semi-minor axis and on the WGS 84
/// spheroid alike; zero when `rect` holds `position`.
///
/// `rect` lies inside [-180, 180] of longitude without crossing the
/// antimeridian, and inside [-90, 90] of latitude.
pub(crate) fn distance_floor(position: Coord<f64>, rect: Rect<f64>) -> f64 {
    let (west, south, east, north) = (rect.min().x, rect.min().y, rect.max().x, rect.max().y);
    let across_meridians = (west..=east).contains(&position.x);
    if across_meridians && (south..=north).contains(&position.y) {
        return 0.0;
    }
    let corners = [(west, south), (west, north), (east, south), (east, north)].map(|(x, y)| Coord { x, y });
    let on_parallels = [south, north].into_iter().filter(|_| across_meridians).map(|y| Coord { x: position.x, y });
    let on_meridians = [west, east].into_iter().filter_map(|x| {
        let y = closest_latitude(position, x);
        (south..=north).contains(&y).then_some(Coord { x, y })
    });
    let least = corners
        .into_iter()
        .chain(on_parallels)
        .chain(on_meridians)
        // A measure that rounds to no number counts as zero, which keeps
        // the bound below the distance.
        .map(|point| SMALLEST_SPHERE.distance(Point(position), Point(point)).max(0.0))
        .fold(f64::INFINITY, f64::min);
    (least - FLOOR_SLACK_METRES).max(0.0)
}

/// The latitude, in degrees, where the meridian at `longitude` comes closest
/// to `position` on the unit sphere: the foot of the great circle through the
/// position perpendicular to it. Beyond either pole, outside [-90, 90], when
/// the meridian lies more than a quarter turn of longitude away, where the
/// closest point of the half meridian is a pole.
fn closest_latitude(position: Coord<f64>, longitude: f64) -> f64 {
    let latitude = position.y.to_radians();
    latitude.sin().atan2(latitude.cos() * (longitude - position.x).to_radians().cos()).to_degrees()
}

#[cfg(test)]
mod tests {
    use crate::distance_floor::{FLOOR_SLACK_METRES, distance_floor};
    use geo::{Coord, Destination, Distance, Geodesic, Haversine, Point, Rect};
    use proptest::prelude::*;

    fn at(longitude: f64, latitude: f64) -> Coord<f64> {
        Coord { x: longitude, y: latitude }
    }

    #[test]
    fn a_rectangle_holding_the_position_is_no_distance_away() {
        for position in [at(14.5, 46.05), at(14.4, 46.0)] {
            let floor = distance_floor(position, Rect::new((14.4, 46.0), (14.6, 46.1)));
            assert!(floor.total_cmp(&0.0).is_eq(), "{position:?}: {floor}");
        }
    }

    /// Due east of the position the closest point of a rectangle spanning
    /// its latitude lies on the rectangle's western meridian, poleward of the
    /// position's own latitude, nearer than the point due east on the
    /// parallel, and the bound stays within the 0.56 % by which the smallest
    /// radius of curvature falls short of the mean sphere's.
    #[test]
    fn the_bound_due_east_measures_to_the_closest_point_of_the_western_meridian() {
        let floor = distance_floor(at(0.0, 60.0), Rect::new((0.1, 59.0), (0.2, 61.0)));
        let along_parallel = Haversine.distance(Point::new(0.0, 60.0), Point::new(0.1, 60.0));
        assert!(floor < along_parallel, "{floor} against {along_parallel}");
        assert!(floor > along_parallel * 0.994, "{floor} against {along_parallel}");
    }

    /// A rectangle a quarter turn of longitude away and more is still
    /// measured from its closest corner.
    #[test]
    fn a_rectangle_beyond_a_quarter_turn_of_longitude_is_measured_from_a_corner() {
        let floor = distance_floor(at(0.0, 10.0), Rect::new((120.0, -5.0), (130.0, 5.0)));
        let corner = Haversine.distance(Point::new(0.0, 10.0), Point::new(120.0, 5.0));
        assert!(floor <= corner && floor > corner * 0.99, "{floor} against {corner}");
    }

    /// A position, a rectangle of up to 0.3 degrees within 0.5 degrees of
    /// it, and a point inside the rectangle by its fractions of the sides.
    fn position_rectangle_point() -> impl Strategy<Value = (Coord<f64>, Rect<f64>, Coord<f64>)> {
        (
            -179.0..179.0_f64,
            -85.0..85.0_f64,
            -0.5..0.5_f64,
            -0.5..0.5_f64,
            0.0..0.3_f64,
            0.0..0.3_f64,
            0.0..=1.0_f64,
            0.0..=1.0_f64,
        )
            .prop_map(|(longitude, latitude, east, north, width, height, across, up)| {
                let west = (longitude + east).clamp(-180.0, 180.0 - width);
                let south = (latitude + north).clamp(-90.0, 90.0 - height);
                let rect = Rect::new((west, south), (west + width, south + height));
                let inside = at(west + width * across, south + height * up);
                (at(longitude, latitude), rect, inside)
            })
    }

    proptest! {
        #[test]
        fn the_bound_lies_below_every_sphere_and_spheroid_distance_to_the_rectangle(
            (position, rect, inside) in position_rectangle_point(),
        ) {
            let floor = distance_floor(position, rect);
            let sphere = Haversine.distance(Point(position), Point(inside));
            let spheroid = Geodesic.distance(Point(position), Point(inside));
            prop_assert!(floor <= sphere && floor <= spheroid, "{floor} past {sphere} or {spheroid} to {inside:?} in {rect:?}");
        }

        /// The closest point of the rectangle along a bearing lies within the
        /// 0.56 % and the slack by which the bound falls short of the sphere.
        #[test]
        fn the_bound_comes_within_the_radius_ratio_of_the_closest_sphere_distance(
            longitude in -170.0..170.0_f64,
            latitude in -80.0..80.0_f64,
            bearing in 0.0..360.0_f64,
            metres in 10.0..50_000.0_f64,
        ) {
            let position = at(longitude, latitude);
            let reached = Haversine.destination(Point(position), bearing, metres).0;
            let floor = distance_floor(position, Rect::new(reached, reached));
            prop_assert!(floor <= metres && floor >= metres * 0.9944 - FLOOR_SLACK_METRES - 1e-6, "{floor} against {metres}");
        }
    }
}
