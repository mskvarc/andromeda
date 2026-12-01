//! The two disjoint parts a geoquery splits registration discovery into
//! (clause 5.10.2.4).
//!
//! A registration matches a geoquery when the geometry the query names
//! possibly contains a location the query would match, and also when the
//! registration declares no such geometry, since it may still serve the area.
//! As one disjunction the two reach no index together: the spatial `GiST`
//! indexes hold only declared geometries, and a row without one is found only
//! by reading every row. Discovery therefore reads the registrations without
//! the geometry and those whose geometry meets the reduced relation as two
//! parts, each through its own partial index, and merges them. The parts are
//! disjoint, so a registration is never counted twice.
//!
//! The selection of the registrations a forwarded query contacts reads the
//! same two parts with the box test alone ([`Judgement::BoxHits`]): the typed
//! judgement of each registration it reads stays the authority, so its
//! preselect only has to keep every registration that judgement keeps.

use andromeda_ngsi_ld_query::{
    geo::{compiled_geo_query::CompiledGeoQuery, registration_area::RegistrationGeometry},
    page_window::PageWindow,
};
use andromeda_postgresql_query::{
    error::RenderError,
    geo_predicate::registration_area,
    geo_reference::ReferenceReading,
    judgement::Judgement,
    page_window::apply_identifier_window,
    stored_geometry::StoredGeometry,
};
use andromeda_postgresql_schema::csr::Csr;
use andromeda_postgresql_seaquery::{
    pg_array::{array_cat, array_of_subquery},
    statement_planning::StatementPlanning,
};
use sea_query::{Condition, Expr as SeaExpr, ExprTrait, Query, SimpleExpr};

/// How PostgreSQL plans a discovery statement: any plan the plan cache
/// chooses, so the reference is spelled into each test.
const DISCOVERY_PLANNING: StatementPlanning = StatementPlanning::Cached;

/// The registrations a geoquery keeps, as two disjoint conditions over the
/// registration's own columns.
pub struct GeometryParts {
    /// The registrations that declare no geometry of the kind the query names.
    pub absent: Condition,
    /// The registrations whose geometry meets the relation the query reduces
    /// to, behind the box test that reaches the spatial index, or whose box
    /// passes that test alone under [`Judgement::BoxHits`].
    pub present: Condition,
}

/// How much of each part [`GeometryParts::member_ids`] reads.
#[derive(Debug, Clone, Copy)]
pub enum PartWindow<'w> {
    /// Every registration the part keeps, in no order.
    Whole,
    /// The registrations of the part that can fall on the page the window
    /// selects: the part read in identifier order through the window widened
    /// to reach the page's end, so the page cut from the merged parts is the
    /// page of their union.
    Through(&'w PageWindow),
}

impl GeometryParts {
    /// `array_cat(ARRAY(<absent ids>), ARRAY(<present ids>))`: the
    /// identifiers of the registrations `base` keeps in each part, read as
    /// `window` says, for an `id = ANY(...)` test. Each part reads its own
    /// partial index.
    #[must_use]
    pub fn member_ids(&self, base: &Condition, window: PartWindow<'_>) -> SimpleExpr {
        array_cat(part_ids(base, &self.absent, window), part_ids(base, &self.present, window))
    }
}

/// `ARRAY(SELECT id ... WHERE base AND part)`, read as `window` says.
fn part_ids(base: &Condition, part: &Condition, window: PartWindow<'_>) -> SimpleExpr {
    let mut select = Query::select();
    // clone: each part's subquery owns the shared filter and its own part
    select.column(Csr::Id).from(Csr::Table).cond_where(base.clone().add(part.clone()));
    match window {
        PartWindow::Whole => {}
        PartWindow::Through(window) => {
            apply_identifier_window(&mut select, SeaExpr::col(Csr::Id), &window.through_page_end());
        }
    }
    array_of_subquery(select.take())
}

/// The two parts `geo` splits a registration read into, the present one
/// judged as `judgement` asks, or `None` when the reduction so judged
/// constrains no geometry and every registration is kept.
///
/// # Errors
///
/// Returns [`RenderError::ReferenceGeometryEncoding`] when the reference
/// geometry has no EWKB spelling the store can bind.
pub fn geometry_parts(geo: &CompiledGeoQuery, judgement: Judgement) -> Result<Option<GeometryParts>, RenderError> {
    let (written, repaired, reach) = registration_geometry_columns(geo);
    // Clause 4.7.2 stores an invalid geometry as written; the relation judges
    // its repaired form, and the box test reads the box the index keys.
    let stored = StoredGeometry::written(SeaExpr::col(reach), SeaExpr::col(repaired), SeaExpr::col(written));
    let Some(area) = registration_area(geo, &stored, ReferenceReading::under(DISCOVERY_PLANNING), judgement)? else {
        return Ok(None);
    };
    Ok(Some(GeometryParts {
        absent: Condition::all().add(SeaExpr::col(written).is_null()),
        // The partial indexes are restricted by the written column.
        present: Condition::all().add(SeaExpr::col(written).is_not_null()).add(area),
    }))
}

/// The columns holding the registration geometry a geoquery is matched
/// against (Table 5.2.9-1): the geometry as written, its repaired form and
/// its great-circle reach.
fn registration_geometry_columns(geo: &CompiledGeoQuery) -> (Csr, Csr, Csr) {
    match RegistrationGeometry::of(geo) {
        RegistrationGeometry::Location => (Csr::Location, Csr::LocationValid, Csr::LocationReach),
        RegistrationGeometry::ObservationSpace => (Csr::ObservationSpace, Csr::ObservationSpaceValid, Csr::ObservationSpaceReach),
        RegistrationGeometry::OperationSpace => (Csr::OperationSpace, Csr::OperationSpaceValid, Csr::OperationSpaceReach),
    }
}

#[cfg(test)]
mod tests {
    use crate::csr::geometry_parts::{GeometryParts, geometry_parts};
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry, positive_distance::PositiveDistance};
    use andromeda_ngsi_ld_query::geo::compiled_geo_query::CompiledGeoQuery;
    use andromeda_postgresql_query::judgement::Judgement;
    use andromeda_postgresql_schema::csr::Csr;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Condition, PostgresQueryBuilder, Query, SelectStatement};
    use std::str::FromStr;

    const LOCATION: &str = "https://uri.etsi.org/ngsi-ld/location";

    fn query(georel: GeoRel, geoproperty: &str, coordinates: &serde_json::Value) -> CompiledGeoQuery {
        CompiledGeoQuery::new(
            georel,
            serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": coordinates })).expect("point parses"),
            geoproperty.parse().expect("valid attribute name"),
        )
    }

    fn near(max_distance: Option<&str>, min_distance: Option<&str>) -> GeoRel {
        GeoRel::Near {
            max_distance: max_distance.map(|metres| PositiveDistance::from_str(metres).expect("positive distance")),
            min_distance: min_distance.map(|metres| PositiveDistance::from_str(metres).expect("positive distance")),
        }
    }

    fn render(condition: Condition) -> SelectStatement {
        Query::select().column(Csr::Id).from(Csr::Table).cond_where(condition).take()
    }

    fn parts(geo: &CompiledGeoQuery) -> (SelectStatement, SelectStatement) {
        let GeometryParts { absent, present } = geometry_parts(geo, Judgement::Relation).expect("renders").expect("constrains the geometry");
        (render(absent), render(present))
    }

    /// Clause 5.10.2.4: a registration that declares no location may still
    /// serve the area, so it forms a part of its own.
    #[test]
    fn a_registration_without_the_geometry_forms_its_own_part() {
        let (absent, present) = parts(&query(GeoRel::Within, LOCATION, &serde_json::json!([1.0, 2.0])));
        assert_statement_snapshot!("geometry-parts-a-registration-without-the-geometry-forms-its-own-part-1", absent);
        assert_statement_snapshot!("geometry-parts-a-registration-without-the-geometry-forms-its-own-part-2", present);
    }

    #[test]
    fn each_space_is_split_on_its_own_column() {
        for (index, iri) in [
            "https://uri.etsi.org/ngsi-ld/observationSpace",
            "https://uri.etsi.org/ngsi-ld/operationSpace",
            "https://example.com/customGeo",
        ]
        .into_iter()
        .enumerate()
        {
            let (absent, present) = parts(&query(GeoRel::Intersects, iri, &serde_json::json!([1.0, 2.0])));
            assert_statement_snapshot!(format!("geometry-parts-each-space-is-split-on-its-own-column-{}", index * 2 + 1), absent);
            assert_statement_snapshot!(format!("geometry-parts-each-space-is-split-on-its-own-column-{}", index * 2 + 2), present);
        }
    }

    /// The geometry a registration declares bounds where its Entities are, so
    /// it is tested with the weakest relation it has to meet to possibly
    /// contain a location the geoquery matches.
    #[test]
    fn every_georel_is_tested_through_its_reduction() {
        let cases = [
            GeoRel::Within,
            GeoRel::Contains,
            GeoRel::Intersects,
            GeoRel::Disjoint,
            GeoRel::Equals,
            GeoRel::Overlaps,
            near(Some("500"), Some("100")),
        ];
        for (index, georel) in cases.into_iter().enumerate() {
            let geo = query(georel, LOCATION, &serde_json::json!([1.0, 2.0]));
            let (_, present) = parts(&geo);
            assert_statement_snapshot!(format!("geometry-parts-every-georel-is-tested-through-its-reduction-{}", index + 1), present);
        }
    }

    /// A registration's area reaches arbitrarily far from its nearest point, so
    /// a minimum distance excludes none, and only a maximum distance bounds it.
    #[test]
    fn a_near_relation_is_tested_against_its_maximum_distance_only() {
        let (_, bounded) = parts(&query(near(Some("500"), Some("100")), LOCATION, &serde_json::json!([13.4, 52.5])));
        assert_statement_snapshot!("geometry-parts-a-near-relation-is-tested-against-its-maximum-distance-only", bounded);
        assert!(
            geometry_parts(&query(near(None, Some("100")), LOCATION, &serde_json::json!([13.4, 52.5])), Judgement::Relation)
                .expect("renders")
                .is_none(),
            "a minimum distance alone keeps every registration"
        );
    }

    /// `near` measures the column cast to `geography`, which reaches no index,
    /// so the box the geometry `GiST` index keys, great-circle reach first,
    /// prefilters it.
    #[test]
    fn a_near_relation_is_prefiltered_by_the_reach_box_the_spatial_index_keys() {
        let (_, present) = parts(&query(near(Some("500"), None), LOCATION, &serde_json::json!([13.4, 52.5])));
        assert_statement_snapshot!("geometry-parts-a-near-relation-is-prefiltered-by-the-reach-box-the-spatial-index-keys", present);
    }

    /// The reduced relation reads the judged geometry, which the index does
    /// not key, so its box is tested explicitly; `disjoint` reduces to a
    /// negation, which admits none.
    #[test]
    fn a_topological_relation_is_prefiltered_by_its_reduced_relations_box() {
        let (_, within) = parts(&query(GeoRel::Within, LOCATION, &serde_json::json!([13.4, 52.5])));
        assert_statement_snapshot!("geometry-parts-a-topological-relation-is-prefiltered-by-its-reduced-relations-box-1", within);
        let (_, disjoint) = parts(&query(GeoRel::Disjoint, LOCATION, &serde_json::json!([13.4, 52.5])));
        assert_statement_snapshot!("geometry-parts-a-topological-relation-is-prefiltered-by-its-reduced-relations-box-2", disjoint);
    }

    /// Clause 5.10.2.4 keeps a registration whose location "possibly
    /// contains" a match; under the box judgement the present part is that
    /// location's box overlapping the reference, with no exact relation.
    #[test]
    fn a_box_judged_part_tests_the_box_alone() {
        let GeometryParts { absent, present } = geometry_parts(&query(GeoRel::Within, LOCATION, &serde_json::json!([1.0, 2.0])), Judgement::BoxHits)
            .expect("renders")
            .expect("constrains the geometry");
        assert_statement_snapshot!("geometry-parts-a-box-judged-part-tests-the-box-alone-1", render(absent));
        assert_statement_snapshot!("geometry-parts-a-box-judged-part-tests-the-box-alone-2", render(present));
    }

    /// `disjoint` reduces to "not within", which a geometry arbitrarily far
    /// from the reference meets, so no box bounds the registrations it keeps.
    #[test]
    fn a_box_judged_disjoint_query_has_no_parts() {
        assert!(
            geometry_parts(&query(GeoRel::Disjoint, LOCATION, &serde_json::json!([1.0, 2.0])), Judgement::BoxHits)
                .expect("renders")
                .is_none()
        );
    }

    #[test]
    fn a_box_judged_minimum_distance_only_query_has_no_parts() {
        assert!(
            geometry_parts(&query(near(None, Some("100")), LOCATION, &serde_json::json!([13.4, 52.5])), Judgement::BoxHits)
                .expect("renders")
                .is_none()
        );
    }

    /// A `near` reads the reach box the spatial index keys against the
    /// envelope of the maximum distance, the minimum distance excluding none.
    #[test]
    fn a_box_judged_near_query_tests_the_envelope_of_its_maximum_distance() {
        let GeometryParts { present, .. } = geometry_parts(
            &query(near(Some("500"), Some("100")), LOCATION, &serde_json::json!([13.4, 52.5])),
            Judgement::BoxHits,
        )
        .expect("renders")
        .expect("constrains the geometry");
        assert_statement_snapshot!(
            "geometry-parts-a-box-judged-near-query-tests-the-envelope-of-its-maximum-distance",
            render(present)
        );
    }

    /// `contains`, `equals` and `overlaps` reduce to the relations whose box
    /// test a registration's geometry has to pass, and under the box judgement
    /// the present part is that test alone.
    #[test]
    fn a_box_judged_contains_equals_and_overlaps_query_tests_the_box_of_its_reduction() {
        for (index, georel) in [GeoRel::Contains, GeoRel::Equals, GeoRel::Overlaps].into_iter().enumerate() {
            let GeometryParts { present, .. } = geometry_parts(&query(georel, LOCATION, &serde_json::json!([1.0, 2.0])), Judgement::BoxHits)
                .expect("renders")
                .expect("constrains the geometry");
            assert_statement_snapshot!(
                format!(
                    "geometry-parts-a-box-judged-contains-equals-and-overlaps-query-tests-the-box-of-its-reduction-{}",
                    index + 1
                ),
                render(present)
            );
        }
    }

    /// Clause 4.10 defines every `georel` on the horizontal plane, so an
    /// altitude on the reference leaves the statement unchanged.
    #[test]
    fn a_three_dimensional_reference_renders_the_same_parts_as_a_two_dimensional_one() {
        for georel in [GeoRel::Within, GeoRel::Contains, GeoRel::Disjoint, near(Some("500"), Some("10"))] {
            let flat = geometry_parts(&query(georel.clone(), LOCATION, &serde_json::json!([1.0, 2.0])), Judgement::Relation)
                .expect("renders")
                .expect("constrains the geometry");
            let elevated = geometry_parts(&query(georel, LOCATION, &serde_json::json!([1.0, 2.0, 3.0])), Judgement::Relation)
                .expect("renders")
                .expect("constrains the geometry");
            let shape = |condition: Condition| {
                Query::select()
                    .column(Csr::Id)
                    .from(Csr::Table)
                    .cond_where(condition)
                    .build(PostgresQueryBuilder)
                    .0
            };
            pretty_assertions::assert_eq!(shape(elevated.present), shape(flat.present));
        }
    }
}
