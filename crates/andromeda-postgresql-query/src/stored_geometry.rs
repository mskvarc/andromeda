//! A stored geometry as a geo-query reads it, and the one box test every
//! relation narrows it by first (clause 4.10).
//!
//! Each stored geometry has two readings. A relation judges the geometry
//! itself: the repaired form of an invalid written geometry, else the written
//! one. A box test reads the box its spatial index keys: the geometry's
//! great-circle reach where it has one, else that same geometry. `near`
//! measures along great-circle edges, and a long edge bows past its vertices,
//! so a box test against the planar box of the vertices alone can discard a
//! geometry the distance keeps. The reach contains the planar box, so the
//! planar relations lose nothing to it either.
//!
//! Every box test is rendered here, against a [`GeometryBox`], which only a
//! [`StoredGeometry`], a stream extent or a stream bucket grown from reaches
//! yields: a bare geometry column never reaches a box test. A workspace
//! architecture check refuses the box operators anywhere else. The order a
//! read takes from a box's index nearest first is rendered against the same
//! box ([`GeometryBox::nearest_first`]).

use crate::geo_reference::{EncodedReference, GeoReference};
use andromeda_ngsi_ld_geometry::{distance_horizon::DistanceHorizon, geo_rel::GeoRel, reach_region::ReachRegion};
use andromeda_postgresql_seaquery::{
    cast::cast,
    literal::false_literal,
    pg_type::PostgresType,
    postgis::{bounding_boxes_overlap, judged_geometry, knn_distance, reach_or_geometry, unindexed_bounding_boxes_overlap},
};
use sea_query::{ExprTrait, SimpleExpr};
use std::iter;

/// One stored geometry: what a relation judges, and the box its index keys.
#[derive(Debug, Clone)]
pub struct StoredGeometry {
    /// The geometry a relation judges.
    judged: SimpleExpr,
    /// `COALESCE(reach, …)`, spelled as the spatial index keys it.
    indexed: SimpleExpr,
}

impl StoredGeometry {
    /// A geometry stored as written beside its repaired form and its reach:
    /// it judges `COALESCE(repaired, written)` and keys
    /// `COALESCE(reach, repaired, written)`.
    #[must_use]
    pub fn written(reach: SimpleExpr, repaired: SimpleExpr, written: SimpleExpr) -> StoredGeometry {
        StoredGeometry {
            // clone: the judged geometry and the indexed box read the same two columns
            judged: judged_geometry(repaired.clone(), written.clone()),
            indexed: reach_or_geometry(reach, [repaired, written]),
        }
    }

    /// A geometry stored already valid beside its reach: it judges the
    /// geometry and keys `COALESCE(reach, geometry)`.
    #[must_use]
    pub fn valid(reach: SimpleExpr, geometry: SimpleExpr) -> StoredGeometry {
        StoredGeometry {
            // clone: the geometry is both judged and the fallback of the box
            judged: geometry.clone(),
            indexed: reach_or_geometry(reach, [geometry]),
        }
    }

    /// The geometry a planar relation judges.
    #[must_use]
    pub fn planar(&self) -> SimpleExpr {
        // clone: each relation operand owns its expression
        self.judged.clone()
    }

    /// The same geometry on the spheroid, which `near` measures on.
    #[must_use]
    pub fn geographic(&self) -> SimpleExpr {
        // clone: each relation operand owns its expression
        cast(self.judged.clone(), PostgresType::Geography)
    }

    /// The box its spatial index keys.
    #[must_use]
    pub fn indexed_box(&self) -> GeometryBox {
        // clone: the box test owns its operand
        GeometryBox(self.indexed.clone())
    }
}

/// A box a geo-query may test: one that covers its geometries as `near`
/// reads them.
#[derive(Debug, Clone)]
pub struct GeometryBox(SimpleExpr);

impl GeometryBox {
    /// The extent of a temporal attribute stream, which the write path grows
    /// from each recorded geometry's reach, else from the geometry.
    #[must_use]
    pub const fn stream_extent(extent: SimpleExpr) -> GeometryBox {
        GeometryBox(extent)
    }

    /// The box of a stream's bucket of `observedAt`, which the write path
    /// grows from each recorded geometry's reach, else from the geometry, and
    /// widens outwards to a grid.
    #[must_use]
    pub const fn stream_bucket(extent: SimpleExpr) -> GeometryBox {
        GeometryBox(extent)
    }

    /// The planar distance from this box to `reference`, which a statement
    /// sorting by it reads from the box's spatial index nearest first. It
    /// orders a read and decides nothing: in degrees, without wrapping across
    /// the antimeridian, it is no measure of clause 4.23.1 distance.
    #[must_use]
    pub fn nearest_first(&self, reference: &EncodedReference) -> SimpleExpr {
        // clone: the distance owns its operand
        knn_distance(self.0.clone(), reference.planar())
    }
}

/// Whether a box test may be served by the box's spatial index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxIndexing {
    /// The test reads the box as its `GiST` index keys it, so the planner may
    /// drive the read from the index.
    Indexed,
    /// The test compares boxes no geometry index stores. For a read another
    /// index already drives: one Entity's instances looked up by its key, or
    /// one Evolution's rows read through its stream index. An indexable test
    /// there lets the planner AND a geometry `GiST` into every lookup, while
    /// this one only spares the exact relation of the rows it discards.
    Unindexed,
}

/// A box test every geometry meeting `georel` against `reference` passes, or
/// `None` when no box bounds what the relation matches.
///
/// The test is the overlap of the box with one of the rectangles of the
/// [`ReachRegion`] the relation reaches around the reference, the region's one
/// owner, each rectangle read as `reference` says. A reference with no
/// coordinates reaches nothing, and the test is `FALSE`.
#[must_use]
pub fn box_test(georel: &GeoRel, reference: &GeoReference<'_>, subject: &GeometryBox, indexing: BoxIndexing) -> Option<SimpleExpr> {
    let overlap = match indexing {
        BoxIndexing::Indexed => bounding_boxes_overlap,
        BoxIndexing::Unindexed => unindexed_bounding_boxes_overlap,
    };
    region_test(&ReachRegion::of(georel, &reference.geometry().planar()), reference, subject, overlap)
}

/// A box test, served by the box's spatial index, that every geometry with a
/// point within `horizon` of `reference` passes, the distance measured on the
/// sphere clause 4.23.1 sorts by: the overlap with one rectangle of the
/// region within the horizon ([`ReachRegion::near`]), read as `reference`
/// says, or `None` when no rectangle bounds that region.
#[must_use]
pub fn horizon_box_test(reference: &GeoReference<'_>, horizon: DistanceHorizon, subject: &GeometryBox) -> Option<SimpleExpr> {
    region_test(
        &ReachRegion::near(&reference.geometry().planar(), horizon),
        reference,
        subject,
        bounding_boxes_overlap,
    )
}

/// A box test, served by the box's spatial index, that every geometry
/// meeting `georel` against `reference` with a point within `horizon` of
/// `origin` passes, the distance measured on the sphere clause 4.23.1 sorts
/// by: the overlap with one rectangle of the lens where the relation's reach
/// and the horizon's region meet ([`ReachRegion::within_horizon`]), each read
/// as `reference` says. `None` where no lens is cut, and a reader then tests
/// [`box_test`] and [`horizon_box_test`] each on its own.
#[must_use]
pub fn lens_box_test(
    origin: &GeoReference<'_>,
    horizon: DistanceHorizon,
    georel: &GeoRel,
    reference: &GeoReference<'_>,
    subject: &GeometryBox,
) -> Option<SimpleExpr> {
    let lens = ReachRegion::within_horizon(georel, &reference.geometry().planar(), &origin.geometry().planar(), horizon)?;
    region_test(&lens, reference, subject, bounding_boxes_overlap)
}

/// `subject` overlapping one of the rectangles of `region` as `overlap` tests
/// it, the rectangles read as `reference` says, or `None` when no rectangle
/// bounds the region.
///
/// The rectangles are tested in the region's order, the last one repeated
/// until they number a power of two, so a statement shape renders one of at
/// most six texts however many rectangles its reference needs, and the plan
/// cache holds as few.
fn region_test(
    region: &ReachRegion,
    reference: &GeoReference<'_>,
    subject: &GeometryBox,
    overlap: fn(SimpleExpr, SimpleExpr) -> SimpleExpr,
) -> Option<SimpleExpr> {
    let rects = region.rects()?;
    let Some(last) = rects.last() else {
        return Some(false_literal());
    };
    let padding = rects.len().next_power_of_two() - rects.len();
    rects
        .iter()
        .chain(iter::repeat_n(last, padding))
        // clone: each rectangle tests the same box
        .map(|rect| {
            overlap(
                subject.0.clone(),
                reference.envelope([rect.min().x, rect.min().y], [rect.max().x, rect.max().y]),
            )
        })
        .reduce(ExprTrait::or)
}

#[cfg(test)]
mod tests {
    use crate::{
        geo_reference::{GeoReference, ReferenceReading},
        stored_geometry::{BoxIndexing, GeometryBox, StoredGeometry, box_test, horizon_box_test, lens_box_test},
    };
    use andromeda_ngsi_ld_geometry::{
        distance_horizon::DistanceHorizon,
        geo_rel::GeoRel,
        geometry::Geometry,
        positive_distance::PositiveDistance,
        reach_region::ReachRegion,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, PostgresQueryBuilder, Query, SelectStatement, SimpleExpr, Value};
    use std::{iter, str::FromStr};

    fn point(longitude: f64, latitude: f64) -> Geometry {
        serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [longitude, latitude] })).expect("point parses")
    }

    fn inline(geometry: &Geometry) -> GeoReference<'_> {
        GeoReference::new(geometry, ReferenceReading::Inline)
    }

    fn once(geometry: &Geometry) -> GeoReference<'_> {
        GeoReference::new(geometry, ReferenceReading::Once)
    }

    fn near(metres: Option<&str>, minimum: Option<&str>) -> GeoRel {
        GeoRel::Near {
            max_distance: metres.map(|metres| PositiveDistance::from_str(metres).expect("positive distance")),
            min_distance: minimum.map(|metres| PositiveDistance::from_str(metres).expect("positive distance")),
        }
    }

    fn column(name: &str) -> SimpleExpr {
        Expr::col((Alias::new("g"), Alias::new(name)))
    }

    fn instance() -> StoredGeometry {
        StoredGeometry::written(column("value_geometry_reach"), column("value_geometry_valid"), column("value_geometry"))
    }

    fn render(expression: SimpleExpr) -> SelectStatement {
        Query::select().expr(expression).to_owned()
    }

    #[test]
    fn a_written_geometry_judges_its_repair_and_keys_its_reach_first() {
        let stored = instance();
        assert_statement_snapshot!(
            "stored-geometry-a-written-geometry-judges-its-repair-and-keys-its-reach-first-1",
            render(stored.planar())
        );
        assert_statement_snapshot!(
            "stored-geometry-a-written-geometry-judges-its-repair-and-keys-its-reach-first-2",
            render(stored.geographic())
        );
        assert_statement_snapshot!(
            "stored-geometry-a-written-geometry-judges-its-repair-and-keys-its-reach-first-3",
            render(box_test(&GeoRel::Within, &inline(&point(1.0, 2.0)), &stored.indexed_box(), BoxIndexing::Indexed).expect("a box"),)
        );
    }

    #[test]
    fn a_valid_geometry_judges_itself_and_keys_its_reach_first() {
        let stored = StoredGeometry::valid(column("location_reach"), column("location"));
        assert_statement_snapshot!(
            "stored-geometry-a-valid-geometry-judges-itself-and-keys-its-reach-first-1",
            render(stored.planar())
        );
        assert_statement_snapshot!(
            "stored-geometry-a-valid-geometry-judges-itself-and-keys-its-reach-first-2",
            render(
                box_test(
                    &near(Some("1000"), None),
                    &inline(&point(0.0, 63.43)),
                    &stored.indexed_box(),
                    BoxIndexing::Indexed
                )
                .expect("a box"),
            )
        );
    }

    #[test]
    fn every_area_relation_admits_the_reference_box() {
        for (index, georel) in [GeoRel::Within, GeoRel::Contains, GeoRel::Intersects, GeoRel::Overlaps, GeoRel::Equals]
            .into_iter()
            .enumerate()
        {
            assert_statement_snapshot!(
                format!("stored-geometry-every-area-relation-admits-the-reference-box-{}", index + 1),
                render(box_test(&georel, &inline(&point(1.0, 2.0)), &instance().indexed_box(), BoxIndexing::Indexed).expect("an area box"),)
            );
        }
    }

    #[test]
    fn disjoint_against_a_point_admits_no_box() {
        assert!(box_test(&GeoRel::Disjoint, &inline(&point(1.0, 2.0)), &instance().indexed_box(), BoxIndexing::Indexed).is_none());
    }

    /// The box inside the unit square is its inner 14 by 14 cells of a
    /// sixteenth, so the strips around it end at 0.0625 and 0.9375.
    #[test]
    fn a_disjoint_box_test_ors_four_strips() {
        let square = geometry(serde_json::json!({
            "type": "Polygon",
            "coordinates": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]]]
        }));
        let statement = render(box_test(&GeoRel::Disjoint, &inline(&square), &instance().indexed_box(), BoxIndexing::Indexed).expect("a box"));
        assert_eq!(
            doubles(&statement),
            [
                [-180.0, -90.0, 0.0625, 90.0],
                [0.9375, -90.0, 180.0, 90.0],
                [0.0625, -90.0, 0.9375, 0.0625],
                [0.0625, 0.9375, 0.9375, 90.0],
            ]
            .concat()
        );
        assert_statement_snapshot!("stored-geometry-a-disjoint-box-test-ors-four-strips", statement);
    }

    /// A `minDistance` alone excludes a box around the reference, so the
    /// test is the four strips around it.
    #[test]
    fn a_minimum_distance_alone_ors_the_strips_around_its_exclusion() {
        let statement = render(
            box_test(
                &near(None, Some("10")),
                &inline(&point(1.0, 2.0)),
                &instance().indexed_box(),
                BoxIndexing::Indexed,
            )
            .expect("a box"),
        );
        let rects = rects_of(&near(None, Some("10")), &point(1.0, 2.0));
        assert_eq!(rects.len(), 4);
        assert_eq!(doubles(&statement), rects.concat());
    }

    fn geometry(value: serde_json::Value) -> Geometry {
        serde_json::from_value::<Geometry>(value).expect("geometry parses")
    }

    /// The doubles `statement` binds, in order.
    fn doubles(statement: &SelectStatement) -> Vec<f64> {
        let (_, values) = statement.build(PostgresQueryBuilder);
        values
            .0
            .iter()
            .filter_map(|value| if let Value::Double(Some(double)) = value { Some(*double) } else { None })
            .collect()
    }

    /// The corners of each rectangle of the region `georel` reaches around
    /// `reference`, in the order an envelope binds them.
    fn rects_of(georel: &GeoRel, reference: &Geometry) -> Vec<[f64; 4]> {
        ReachRegion::of(georel, &reference.planar())
            .rects()
            .expect("a bounded region")
            .iter()
            .map(|rect| [rect.min().x, rect.min().y, rect.max().x, rect.max().y])
            .collect()
    }

    /// A line along the diagonal is covered by 32 boxes along it, each tested.
    #[test]
    fn a_box_test_of_a_diagonal_line_ors_its_cover() {
        let diagonal = geometry(serde_json::json!({ "type": "LineString", "coordinates": [[0.0, 0.0], [0.1, 0.1]] }));
        let statement = render(box_test(&GeoRel::Intersects, &inline(&diagonal), &instance().indexed_box(), BoxIndexing::Indexed).expect("a box"));
        let rects = rects_of(&GeoRel::Intersects, &diagonal);
        assert_eq!(rects.len(), 32);
        assert_eq!(doubles(&statement).len(), 128);
        assert_eq!(doubles(&statement), rects.concat());
        assert_statement_snapshot!("stored-geometry-a-box-test-of-a-diagonal-line-ors-its-cover", statement);
    }

    /// Three parts take three rectangles, and the test repeats the last one
    /// to four terms, the next power of two.
    #[test]
    fn a_box_test_of_three_rects_pads_to_four() {
        let parts = geometry(serde_json::json!({
            "type": "MultiPolygon",
            "coordinates": [
                [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]]],
                [[[5.0, 5.0], [6.0, 5.0], [6.0, 6.0], [5.0, 6.0], [5.0, 5.0]]],
                [[[9.0, 9.0], [10.0, 9.0], [10.0, 10.0], [9.0, 10.0], [9.0, 9.0]]]
            ]
        }));
        let statement = render(box_test(&GeoRel::Within, &inline(&parts), &instance().indexed_box(), BoxIndexing::Indexed).expect("a box"));
        let mut rects = rects_of(&GeoRel::Within, &parts);
        assert_eq!(rects.len(), 3);
        rects.extend(rects.last().copied());
        assert_eq!(doubles(&statement), rects.concat());
        assert_statement_snapshot!("stored-geometry-a-box-test-of-three-rects-pads-to-four", statement);
    }

    /// One position reaches one envelope, its corners the near region's.
    #[test]
    fn a_box_test_of_a_point_near_reads_one_envelope() {
        let reference = point(4.5, 52.5);
        let statement = render(box_test(&near(Some("2000"), None), &inline(&reference), &instance().indexed_box(), BoxIndexing::Indexed).expect("a box"));
        let rects = rects_of(&near(Some("2000"), None), &reference);
        assert_eq!(rects.len(), 1);
        assert_eq!(doubles(&statement), rects.concat());
    }

    #[test]
    fn a_reference_with_no_coordinates_admits_no_geometry() {
        let empty = geometry(serde_json::json!({ "type": "MultiPoint", "coordinates": [] }));
        assert_statement_snapshot!(
            "stored-geometry-a-reference-with-no-coordinates-admits-no-geometry",
            render(box_test(&GeoRel::Within, &inline(&empty), &instance().indexed_box(), BoxIndexing::Indexed).expect("a box"))
        );
    }

    #[test]
    fn a_near_box_is_the_near_envelope_of_the_reference() {
        let reference = point(4.5, 52.5);
        assert_statement_snapshot!(
            "stored-geometry-a-near-box-is-the-near-envelope-of-the-reference",
            render(box_test(&near(Some("2000"), None), &inline(&reference), &instance().indexed_box(), BoxIndexing::Indexed).expect("a box"),)
        );
    }

    #[test]
    fn a_near_box_across_the_antimeridian_tests_both_halves() {
        assert_statement_snapshot!(
            "stored-geometry-a-near-box-across-the-antimeridian-tests-both-halves",
            render(
                box_test(
                    &near(Some("300"), None),
                    &inline(&point(179.999, -17.0)),
                    &instance().indexed_box(),
                    BoxIndexing::Indexed,
                )
                .expect("a box"),
            )
        );
    }

    /// `near` is measured on the spheroid, where 5 000 m due north of the
    /// equator is latitude 0.045 218 4, beyond the 0.044 966 a box grown on
    /// the sphere would reach.
    #[test]
    fn a_near_box_covers_the_spheroidal_reach_of_the_reference() {
        assert_statement_snapshot!(
            "stored-geometry-a-near-box-covers-the-spheroidal-reach-of-the-reference",
            render(
                box_test(
                    &near(Some("5000"), None),
                    &inline(&point(0.0, 0.0)),
                    &instance().indexed_box(),
                    BoxIndexing::Indexed
                )
                .expect("a box"),
            )
        );
    }

    #[test]
    fn an_unindexed_box_compares_box2d_values() {
        assert_statement_snapshot!(
            "stored-geometry-an-unindexed-box-compares-box2d-values",
            render(
                box_test(
                    &near(Some("2000"), None),
                    &inline(&point(4.5, 52.5)),
                    &instance().indexed_box(),
                    BoxIndexing::Unindexed
                )
                .expect("a box"),
            )
        );
    }

    #[test]
    fn a_stream_extent_is_tested_bare() {
        assert_statement_snapshot!(
            "stored-geometry-a-stream-extent-is-tested-bare",
            render(
                box_test(
                    &GeoRel::Intersects,
                    &inline(&point(1.0, 2.0)),
                    &GeometryBox::stream_extent(column("value_extent")),
                    BoxIndexing::Indexed,
                )
                .expect("a box"),
            )
        );
    }

    /// The order is spelled on the expression the hoisted `location` index
    /// keys, `COALESCE(location_reach, location)`, so the planner reads it
    /// from that index.
    #[test]
    fn the_nearest_order_spells_the_index_expression() {
        let stored = StoredGeometry::valid(column("location_reach"), column("location"));
        let reference = point(14.5, 46.05);
        for (index, reading) in [ReferenceReading::Inline, ReferenceReading::Once].into_iter().enumerate() {
            let encoded = GeoReference::new(&reference, reading).encoded().expect("encodes");
            assert_statement_snapshot!(
                format!("stored-geometry-the-nearest-order-spells-the-index-expression-{}", index + 1),
                render(stored.indexed_box().nearest_first(&encoded))
            );
        }
    }

    /// 1 234.5 m over the smallest WGS 84 radius of curvature is 0.011 164 4
    /// degrees of latitude, and of longitude that over the cosine of the
    /// northern edge, 46.061 165 4, each side pushed out by a further 1e-6.
    #[test]
    fn a_horizon_box_reads_the_envelope_of_the_horizon() {
        let horizon = DistanceHorizon::try_from(1234.5).expect("a horizon");
        assert_statement_snapshot!(
            "stored-geometry-a-horizon-box-reads-the-envelope-of-the-horizon",
            render(horizon_box_test(&inline(&point(14.5, 46.05)), horizon, &instance().indexed_box()).expect("a box"))
        );
    }

    /// A stored box may fall short of its geometry's reach by the tolerance,
    /// so a horizon of no distance still tests the reference padded by it.
    #[test]
    fn a_horizon_of_zero_metres_reads_the_padded_reference_box() {
        let horizon = DistanceHorizon::try_from(0.0).expect("a horizon");
        assert_statement_snapshot!(
            "stored-geometry-a-horizon-of-zero-metres-reads-the-padded-reference-box",
            render(horizon_box_test(&inline(&point(14.5, 46.05)), horizon, &instance().indexed_box()).expect("a box"))
        );
    }

    #[test]
    fn a_horizon_across_the_antimeridian_tests_both_halves_read_once() {
        let horizon = DistanceHorizon::try_from(400.0).expect("a horizon");
        assert_statement_snapshot!(
            "stored-geometry-a-horizon-across-the-antimeridian-tests-both-halves-read-once",
            render(horizon_box_test(&once(&point(179.999, 0.0)), horizon, &instance().indexed_box()).expect("a box"))
        );
    }

    /// `ST_MakeValid` nodes the bowtie at (0, -60), and the great-circle arc
    /// of its repaired edge to (-170, -70) reaches -87.772, so both boxes
    /// reach the south pole and span every longitude, where the written edges
    /// reach no further south than -70.
    #[test]
    fn the_boxes_around_a_self_crossing_reference_cover_the_arcs_of_its_repair() {
        let bowtie = serde_json::from_value::<Geometry>(serde_json::json!({
            "type": "Polygon",
            "coordinates": [[[-170.0, -50.0], [170.0, -70.0], [170.0, -50.0], [-170.0, -70.0], [-170.0, -50.0]]]
        }))
        .expect("polygon parses");
        assert_statement_snapshot!(
            "stored-geometry-the-boxes-around-a-self-crossing-reference-cover-the-arcs-of-its-repair-1",
            render(box_test(&near(Some("1000"), None), &inline(&bowtie), &instance().indexed_box(), BoxIndexing::Indexed).expect("a box"),)
        );
        let horizon = DistanceHorizon::try_from(0.0).expect("a horizon");
        assert_statement_snapshot!(
            "stored-geometry-the-boxes-around-a-self-crossing-reference-cover-the-arcs-of-its-repair-2",
            render(horizon_box_test(&inline(&bowtie), horizon, &instance().indexed_box()).expect("a box"))
        );
    }

    /// The lens of a 1 km circle around (1, 2) and a horizon around (1.05, 2),
    /// 5.57 km east of it, or `None` where no lens is cut.
    fn lens_of(horizon: f64) -> Option<SelectStatement> {
        let (centre, origin) = (point(1.0, 2.0), point(1.05, 2.0));
        let horizon = DistanceHorizon::try_from(horizon).expect("a horizon");
        lens_box_test(
            &inline(&origin),
            horizon,
            &near(Some("1000"), None),
            &inline(&centre),
            &instance().indexed_box(),
        )
        .map(render)
    }

    /// A horizon of 4.8 km reaches 234 m into the circle: the lens's
    /// rectangles are tested in the region's order, the last repeated until
    /// they number a power of two.
    #[test]
    fn a_lens_box_test_ors_the_rectangles_of_the_lens() {
        let statement = lens_of(4_800.0).expect("a lens");
        let lens = ReachRegion::within_horizon(
            &near(Some("1000"), None),
            &point(1.0, 2.0).planar(),
            &point(1.05, 2.0).planar(),
            DistanceHorizon::try_from(4_800.0).expect("a horizon"),
        )
        .expect("a lens");
        let mut rects: Vec<[f64; 4]> = lens
            .rects()
            .expect("a bounded region")
            .iter()
            .map(|rect| [rect.min().x, rect.min().y, rect.max().x, rect.max().y])
            .collect();
        assert!(rects.len() > 1 && rects.len() <= 14, "{rects:?}");
        let padding = rects.len().next_power_of_two() - rects.len();
        rects.extend(iter::repeat_n(rects.last().copied().expect("a rectangle"), padding));
        assert_eq!(doubles(&statement), rects.concat());
        assert_statement_snapshot!("stored-geometry-a-lens-box-test-ors-the-rectangles-of-the-lens", statement);
    }

    /// A horizon of 4 km stops short of the circle's box, so no lens is cut.
    #[test]
    fn a_horizon_apart_from_the_reach_cuts_no_lens() {
        assert!(lens_of(4_000.0).is_none());
    }

    /// A statement planned without its values rebuilds a box spelled into its
    /// test on every probe, so each rectangle of the envelope reads as a
    /// scalar subquery beside the reference.
    #[test]
    fn a_near_box_of_a_reference_read_once_reads_each_rectangle_once() {
        assert_statement_snapshot!(
            "stored-geometry-a-near-box-of-a-reference-read-once-reads-each-rectangle-once-1",
            render(
                box_test(
                    &near(Some("2000"), None),
                    &once(&point(4.5, 52.5)),
                    &instance().indexed_box(),
                    BoxIndexing::Indexed
                )
                .expect("a box"),
            )
        );
        assert_statement_snapshot!(
            "stored-geometry-a-near-box-of-a-reference-read-once-reads-each-rectangle-once-2",
            render(
                box_test(
                    &near(Some("300"), None),
                    &once(&point(179.999, -17.0)),
                    &instance().indexed_box(),
                    BoxIndexing::Indexed
                )
                .expect("a box"),
            )
        );
    }
}
