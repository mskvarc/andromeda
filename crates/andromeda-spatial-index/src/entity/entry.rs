//! One entity's geometry, as the tree holds it.

use crate::partitioned_rtree::Indexed;
use andromeda_ngsi_ld_geometry::{
    form::GeometryForm,
    great_circle_reach::repaired_great_circle_bounds,
    planar::{PlanarGeometry, PlanarPoint},
};
use andromeda_ngsi_ld_lexicon::identifier_spelling::IdentifierSpelling;
use rstar::{AABB, RTreeObject};

/// A single entity's geometry, indexed under one
/// [`SpatialKey`](crate::key::SpatialKey), as its identifier and the envelope
/// the tree finds it under.
///
/// The index never decides a relation: the store applies it to every
/// candidate, so an entry needs nothing beyond its envelope. The tree packs
/// its entries into leaves at their own size, and most located entities are a
/// single `Point`, so a point entry is its identifier and its two coordinates,
/// 24 bytes. Any other geometry keeps its envelope behind one box, so its entry
/// is no larger and adds 32 bytes of heap whatever its vertex count.
///
/// The envelope is the geometry's great-circle bounds rather than its planar
/// bounding rectangle, grown to cover the form `ST_MakeValid` repairs it into,
/// which the store judges and keys its reach by. `near` measures along
/// great-circle edges, which bow past the vertices of a long edge, and an
/// entry whose box stopped at its vertices would be missing from a `near`
/// candidate set its bulge belongs in. The edges of a self-crossing polygon's
/// repair can bow further than its written edges do. The box still contains
/// the planar rectangle, so the planar relations lose nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct SpatialEntry(EntryForm);

/// An entry as its geometry lets it be held.
///
/// The identifier's handle is never null, which leaves room to tell the two
/// forms apart without a tag of their own.
#[derive(Debug, Clone, PartialEq)]
enum EntryForm {
    /// A `Point`, held as its projection. Its great-circle bounds are the point
    /// itself, on the antimeridian and at a pole too, so its envelope is the
    /// degenerate box at its coordinates.
    Point {
        /// The entity the geometry belongs to.
        entity_id: IdentifierSpelling,
        /// The point's horizontal projection.
        position: PlanarPoint,
    },
    /// Any other geometry, held as its envelope alone.
    Shape {
        /// The entity the geometry belongs to.
        entity_id: IdentifierSpelling,
        /// Axis-aligned box covering the geometry and its repair read with
        /// great-circle edges, computed once here: the tree asks for it on every
        /// comparison. Boxed so the entry stays the size of a point entry.
        envelope: Box<AABB<[f64; 2]>>,
    },
}

impl SpatialEntry {
    /// An entry for one entity, or `None` if the geometry has no bounding
    /// rectangle.
    ///
    /// The identifier is any clause 4.5.1 entity identifier, not only a URN,
    /// as the spelling the store tells entities apart by: an entity the tree
    /// could not hold would be missing from a partition the query path reads
    /// as complete. The back-index and the write records name the entity by
    /// this one allocation.
    ///
    /// An empty collection has no rectangle and therefore no way to be
    /// prefiltered; refusing to index it is what keeps the tree's answer and
    /// the exact predicate's answer the same.
    #[must_use]
    pub fn new(entity_id: IdentifierSpelling, geometry: &GeometryForm) -> Option<SpatialEntry> {
        let form = match geometry {
            GeometryForm::Point(position) => EntryForm::Point {
                entity_id,
                position: PlanarPoint::project(position),
            },
            GeometryForm::MultiPoint(_)
            | GeometryForm::LineString(_)
            | GeometryForm::MultiLineString(_)
            | GeometryForm::Polygon(_)
            | GeometryForm::MultiPolygon(_) => {
                let rect = repaired_great_circle_bounds(&PlanarGeometry::project(geometry))?;
                EntryForm::Shape {
                    entity_id,
                    envelope: Box::new(AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y])),
                }
            }
        };
        Some(SpatialEntry(form))
    }
}

impl Indexed for SpatialEntry {
    type Id = IdentifierSpelling;

    fn id(&self) -> &IdentifierSpelling {
        match &self.0 {
            EntryForm::Point { entity_id, .. } | EntryForm::Shape { entity_id, .. } => entity_id,
        }
    }
}

impl RTreeObject for SpatialEntry {
    type Envelope = AABB<[f64; 2]>;

    fn envelope(&self) -> AABB<[f64; 2]> {
        match &self.0 {
            EntryForm::Point { position, .. } => AABB::from_point([position.longitude(), position.latitude()]),
            EntryForm::Shape { envelope, .. } => **envelope,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{entity::entry::SpatialEntry, partitioned_rtree::Indexed};
    use andromeda_ngsi_ld_geometry::{
        form::{GeometryForm, PolygonRings},
        great_circle_reach::repaired_great_circle_bounds,
        line_string_coordinates::LineStringCoordinates,
        linear_ring::LinearRing,
        planar::PlanarGeometry,
        position::Position,
    };
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, identifier_spelling::IdentifierSpelling};
    use pretty_assertions::assert_eq;
    use rstar::{AABB, RTreeObject};

    fn spelled(raw: &str) -> IdentifierSpelling {
        IdentifierSpelling::from(&raw.parse::<Identifier>().expect("a well-formed URI"))
    }

    fn position(longitude: f64, latitude: f64) -> Position {
        Position::try_new(longitude, latitude, None).expect("a test position lies on the CRS84 axes")
    }

    fn point(longitude: f64, latitude: f64) -> GeometryForm {
        GeometryForm::Point(position(longitude, latitude))
    }

    /// A polygon whose one ring runs through `corners` and back to the first.
    fn polygon(corners: &[(f64, f64)]) -> GeometryForm {
        let ring = corners
            .iter()
            .chain(corners.first())
            .map(|&(longitude, latitude)| position(longitude, latitude))
            .collect();
        GeometryForm::Polygon(PolygonRings::new(vec![LinearRing::try_new(ring).expect("a test ring is closed")]))
    }

    /// The box between two corners, as a polygon.
    fn rectangle(west: f64, south: f64, east: f64, north: f64) -> GeometryForm {
        polygon(&[(west, south), (east, south), (east, north), (west, north)])
    }

    /// Points on the antimeridian seam and at both poles, and an ordinary one.
    fn points() -> [GeometryForm; 6] {
        [
            point(8.8072, 53.0758),
            point(180.0, -17.0),
            point(-180.0, -17.0),
            point(45.0, 90.0),
            point(0.0, -90.0),
            GeometryForm::Point(Position::try_new(8.8072, 53.0758, Some(34.5)).expect("a test position lies on the CRS84 axes")),
        ]
    }

    /// Polygons beside Bremen, against the seam and around the north pole, and
    /// a line across the seam.
    fn shapes() -> [GeometryForm; 4] {
        [
            rectangle(8.80, 53.07, 8.81, 53.08),
            rectangle(179.0, -18.0, 180.0, -16.0),
            polygon(&[(0.0, 89.0), (90.0, 89.0), (180.0, 89.0), (-90.0, 89.0)]),
            GeometryForm::LineString(
                LineStringCoordinates::try_new(vec![position(179.5, -17.0), position(-179.5, -17.0)]).expect("a test line has two positions"),
            ),
        ]
    }

    /// The box the tree finds an entry of `geometry` under: its great-circle
    /// bounds grown over the arcs of its repair.
    fn repaired_envelope(geometry: &GeometryForm) -> AABB<[f64; 2]> {
        let rect = repaired_great_circle_bounds(&PlanarGeometry::project(geometry)).expect("a test geometry has coordinates");
        AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y])
    }

    #[test]
    fn a_point_entry_is_its_identifier_and_two_coordinates() {
        assert_eq!(size_of::<SpatialEntry>(), 24);
    }

    #[test]
    fn an_entry_is_found_under_the_repaired_great_circle_envelope_of_its_geometry() {
        for geometry in points().iter().chain(&shapes()) {
            let entry = SpatialEntry::new(spelled("urn:ngsi-ld:Vehicle:A"), geometry).expect("a test geometry has coordinates");
            assert_eq!(entry.id(), &spelled("urn:ngsi-ld:Vehicle:A"));
            assert_eq!(entry.envelope(), repaired_envelope(geometry), "{geometry:?}");
        }
    }

    #[test]
    fn a_geometry_with_no_coordinates_makes_no_entry() {
        assert_eq!(SpatialEntry::new(spelled("urn:ngsi-ld:Vehicle:A"), &GeometryForm::MultiPoint(Vec::new())), None);
        assert_eq!(
            SpatialEntry::new(spelled("urn:ngsi-ld:Vehicle:A"), &GeometryForm::Polygon(PolygonRings::new(Vec::new()))),
            None
        );
    }
}
