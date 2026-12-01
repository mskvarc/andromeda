//! Projection of a geometry onto the horizontal plane for evaluation.
//!
//! Altitude is dropped here, deliberately and by specification. ETSI GS CIM 009
//! v1.9.1 clause 4.10 defines `georel` by reference to OGC 06-103r4, whose
//! clause 6.1.2.5 excludes z from every spatial operation and whose clause
//! 6.1.15.1 defines the relational operators over geometries projected onto the
//! two-dimensional horizontal spatial reference plane. A
//! third ordinate therefore never enters a `georel` verdict, and the geometry
//! the evaluator sees is this projection rather than the wire form.
//!
//! `geo` is the computation engine because there is no maintained Rust crate
//! offering geographic predicates over three-dimensional coordinates: `geo` and
//! its `geo_types` foundation are two-dimensional by construction, and the
//! alternatives either wrap GEOS (which is likewise planar for these
//! predicates) or address rendering rather than geography. Rather than
//! reimplement a geometry kernel, altitude is modelled in this crate's own
//! types and evaluation stays on the projection, which is what the
//! specification asks for anyway.
//!
//! A projection is computed when a spatial operation asks for one and is not
//! kept beside the geometry it was projected from: a stored geometry would
//! otherwise hold every coordinate twice. Code that evaluates one geometry
//! against many others projects it once and reuses the [`PlanarGeometry`],
//! which also keeps the arc index a `near` test builds over it, so that index
//! is built once for the projection's life rather than once per pair.

use crate::{
    arc_index::{IndexedArc, arc_tree},
    form::{GeometryForm, PolygonRings},
    line_string_coordinates::LineStringCoordinates,
    position::Position,
};
use derive_where::derive_where;
use geo::{BoundingRect, Coord, Geometry as GeoGeometry, LineString, MultiLineString, MultiPoint, MultiPolygon, Point, Polygon, Rect};
use rstar::RTree;
use std::sync::OnceLock;

/// A geometry projected onto the horizontal plane, the form every clause 4.10
/// relation is evaluated over.
///
/// The projection is a distinct value, not a view: the form it was projected
/// from keeps every altitude it arrived with. Equality is over the projected
/// geometry alone; whether its arcs are indexed yet changes nothing about it.
#[derive(Clone)]
#[derive_where(Debug, PartialEq)]
pub struct PlanarGeometry {
    /// The projected geometry.
    geometry: GeoGeometry<f64>,
    /// The great-circle arcs of the geometry in an R-tree, built by the first
    /// `near` test that measures against them. Boxed so a projection no `near`
    /// reaches pays one pointer for it, and kept by a clone.
    #[derive_where(skip)]
    arcs: OnceLock<Box<RTree<IndexedArc>>>,
}

impl PlanarGeometry {
    /// Project a geometry form onto the horizontal plane.
    ///
    /// Infallible: every form has a projection, including the degenerate ones
    /// RFC 7946 permits.
    #[must_use]
    pub fn project(form: &GeometryForm) -> PlanarGeometry {
        PlanarGeometry::of(project(form))
    }

    /// A projection holding `geometry`, its arcs not yet indexed.
    const fn of(geometry: GeoGeometry<f64>) -> PlanarGeometry {
        PlanarGeometry {
            geometry,
            arcs: OnceLock::new(),
        }
    }

    /// The projection as the `geo` geometry the evaluators compute over.
    pub(crate) const fn as_geo(&self) -> &GeoGeometry<f64> {
        &self.geometry
    }

    /// The great-circle arcs of the projection indexed by their bounds, built
    /// on the first call and shared by every later one.
    pub(crate) fn arcs(&self) -> &RTree<IndexedArc> {
        self.arcs.get_or_init(|| Box::new(arc_tree(&self.geometry)))
    }

    /// Axis-aligned bounding rectangle of the projection, or `None` for a
    /// geometry with no coordinates, such as a Polygon with no rings.
    #[must_use]
    pub fn bounding_rect(&self) -> Option<Rect<f64>> {
        self.geometry.bounding_rect()
    }
}

/// A position projected onto the horizontal plane: its longitude and latitude
/// in degrees, without the [`PlanarGeometry`] around them.
///
/// A [`PlanarGeometry`] is as large as its largest kind of geometry. A
/// structure that holds many points keeps this instead, two coordinates, and
/// builds the point's [`PlanarGeometry`] where a relation is evaluated, which
/// allocates nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanarPoint(Coord<f64>);

impl PlanarPoint {
    /// Project a position onto the horizontal plane.
    #[must_use]
    pub const fn project(position: &Position) -> PlanarPoint {
        PlanarPoint(coord(position))
    }

    /// The longitude, in degrees.
    #[must_use]
    pub const fn longitude(self) -> f64 {
        self.0.x
    }

    /// The latitude, in degrees.
    #[must_use]
    pub const fn latitude(self) -> f64 {
        self.0.y
    }
}

// Written by hand: a derived `From` converts only from the wrapped `geo`
// geometry, and a projected point becomes one inside a `Point`.
impl From<PlanarPoint> for PlanarGeometry {
    fn from(point: PlanarPoint) -> PlanarGeometry {
        PlanarGeometry::of(GeoGeometry::Point(Point(point.0)))
    }
}

/// Drop the altitude of every position of a geometry form.
fn project(form: &GeometryForm) -> GeoGeometry<f64> {
    match form {
        GeometryForm::Point(position) => GeoGeometry::Point(Point::from(coord(position))),
        GeometryForm::MultiPoint(positions) => {
            GeoGeometry::MultiPoint(MultiPoint::new(positions.iter().map(|position| Point::from(coord(position))).collect()))
        }
        GeometryForm::LineString(line) => GeoGeometry::LineString(line_string(line.positions())),
        GeometryForm::MultiLineString(lines) => GeoGeometry::MultiLineString(MultiLineString::new(
            lines.iter().map(LineStringCoordinates::positions).map(line_string).collect(),
        )),
        GeometryForm::Polygon(rings) => GeoGeometry::Polygon(polygon(rings)),
        GeometryForm::MultiPolygon(polygons) => GeoGeometry::MultiPolygon(MultiPolygon::new(polygons.iter().map(polygon).collect())),
    }
}

/// Drop the altitude of a position, keeping its horizontal ordinates.
const fn coord(position: &Position) -> Coord<f64> {
    Coord {
        x: position.longitude(),
        y: position.latitude(),
    }
}

/// Project a run of positions onto a planar line string.
fn line_string(positions: &[Position]) -> LineString<f64> {
    LineString(positions.iter().map(coord).collect())
}

/// Project the rings of a polygon, the first being the exterior ring.
///
/// A polygon with no rings projects to one with an empty exterior ring, which
/// is what `"coordinates": []` means: an area enclosing nothing.
fn polygon(rings: &PolygonRings) -> Polygon<f64> {
    let rings = rings.rings();
    let exterior = rings.first().map_or_else(|| LineString(Vec::new()), |ring| line_string(ring.positions()));
    let interiors = rings.iter().skip(1).map(|ring| line_string(ring.positions())).collect();
    Polygon::new(exterior, interiors)
}

#[cfg(test)]
mod tests {
    use crate::{
        form::{GeometryForm, PolygonRings},
        linear_ring::LinearRing,
        planar::{PlanarGeometry, PlanarPoint, project},
        position::Position,
    };
    use geo::{Geometry as GeoGeometry, LineString, Point, Polygon};
    use std::ptr;

    // Written by hand: fixtures across this crate build a projection straight
    // from a `geo` geometry, which production code never does.
    impl From<GeoGeometry<f64>> for PlanarGeometry {
        fn from(geometry: GeoGeometry<f64>) -> PlanarGeometry {
            PlanarGeometry::of(geometry)
        }
    }

    fn tall(longitude: f64, latitude: f64, altitude: f64) -> Position {
        Position::try_new(longitude, latitude, Some(altitude)).expect("a test position lies on the CRS84 axes")
    }

    fn ring(positions: Vec<Position>) -> LinearRing {
        LinearRing::try_new(positions).expect("a test ring is closed and long enough")
    }

    #[test]
    fn projecting_a_point_drops_its_altitude() {
        let projected = project(&GeometryForm::Point(tall(13.38, 52.52, 34.5)));
        pretty_assertions::assert_eq!(projected, GeoGeometry::Point(Point::new(13.38, 52.52)));
    }

    #[test]
    fn a_projected_position_builds_the_projection_of_its_point() {
        for position in [tall(13.38, 52.52, 34.5), tall(180.0, -17.0, 0.0), tall(-180.0, 90.0, 2.0)] {
            let point = PlanarPoint::project(&position);
            pretty_assertions::assert_eq!((point.longitude(), point.latitude()), (position.longitude(), position.latitude()));
            pretty_assertions::assert_eq!(PlanarGeometry::from(point), PlanarGeometry::project(&GeometryForm::Point(position)));
        }
    }

    #[test]
    fn projecting_a_polygon_keeps_its_closed_exterior_ring() {
        let form = GeometryForm::Polygon(PolygonRings::new(vec![ring(vec![
            tall(0.0, 0.0, 1.0),
            tall(1.0, 0.0, 1.0),
            tall(1.0, 1.0, 1.0),
            tall(0.0, 0.0, 1.0),
        ])]));
        let GeoGeometry::Polygon(projected) = project(&form) else {
            panic!("expected a Polygon");
        };
        let exterior = projected.exterior();
        pretty_assertions::assert_eq!(exterior.0.len(), 4);
        pretty_assertions::assert_eq!(exterior.0.first(), exterior.0.last());
    }

    #[test]
    fn projecting_a_polygon_with_no_rings_yields_an_empty_exterior() {
        let GeoGeometry::Polygon(projected) = project(&GeometryForm::Polygon(PolygonRings::new(Vec::new()))) else {
            panic!("expected a Polygon");
        };
        assert!(projected.exterior().0.is_empty(), "an empty ring list projects to an empty exterior");
    }

    #[test]
    fn projecting_a_polygon_keeps_the_rings_after_the_first_as_interiors() {
        let exterior_ring = ring(vec![tall(0.0, 0.0, 1.0), tall(4.0, 0.0, 1.0), tall(4.0, 4.0, 1.0), tall(0.0, 0.0, 1.0)]);
        let interior_ring = ring(vec![tall(1.0, 1.0, 1.0), tall(2.0, 1.0, 1.0), tall(2.0, 2.0, 1.0), tall(1.0, 1.0, 1.0)]);
        let form = GeometryForm::Polygon(PolygonRings::new(vec![exterior_ring, interior_ring]));
        let GeoGeometry::Polygon(projected) = project(&form) else {
            panic!("expected a Polygon");
        };
        pretty_assertions::assert_eq!(projected.interiors().len(), 1);
    }

    fn square() -> PlanarGeometry {
        PlanarGeometry::from(GeoGeometry::Polygon(Polygon::new(
            LineString::from(vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)]),
            Vec::new(),
        )))
    }

    #[test]
    fn a_projection_indexes_its_arcs_once() {
        let projection = square();
        let first = projection.arcs();
        assert!(ptr::eq(first, projection.arcs()), "the second call reads the tree the first built");
        // The square's four edges, each one arc.
        pretty_assertions::assert_eq!(first.size(), 4);
    }

    #[test]
    fn a_projection_with_built_arcs_equals_one_without() {
        let built = square();
        pretty_assertions::assert_eq!(built.arcs().size(), 4);
        let kept = built.clone();
        pretty_assertions::assert_eq!(kept, square());
        assert!(kept.arcs.get().is_some(), "a clone keeps the tree already built");
        pretty_assertions::assert_eq!(kept, built);
    }
}
