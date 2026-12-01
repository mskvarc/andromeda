//! The statement a forwarded operation reads its candidate registrations
//! with (clauses 5.9.2.4, 5.10.2.4 and 5.12), beside discovery's statement.
//!
//! The typed judgement of each registration read is the authority, and it reads
//! the geometry as written where the database relation would read its repaired
//! form, so the statement narrows by a geoquery with the box test alone, a box
//! that covers both forms. Each registration the box test drops is one the
//! judgement drops too.

use crate::csr::{
    coverage::Coverage,
    expiry_predicate::not_expired,
    geometry_parts::{GeometryParts, PartWindow, geometry_parts},
    registration_select::registration_select,
};
use andromeda_ngsi_ld_query::{csr::expanded_entity_specification::ExpandedEntitySpecification, geo::compiled_geo_query::CompiledGeoQuery};
use andromeda_postgresql_query::{error::RenderError, judgement::Judgement};
use andromeda_postgresql_schema::csr::Csr;
use andromeda_postgresql_seaquery::pg_array::any;
use sea_query::{Condition, Expr as SeaExpr, ExprTrait, Order, SelectStatement};
use tracing::warn;

/// The unexpired registrations whose `information` may match some member of
/// `entities`, oldest first, and, under a `geo` that bounds the geometry it
/// names, only those declaring no such geometry or whose box passes the
/// relation's box test, each part read through its partial index.
#[must_use]
pub fn forwarding_preselect(entities: &[ExpandedEntitySpecification<'_>], geo: Option<&CompiledGeoQuery>) -> SelectStatement {
    let mut select = registration_select();
    let covered = Coverage::any_of(entities, &[]);
    match geo.and_then(|geo| widened_on_encoding_failure(geometry_parts(geo, Judgement::BoxHits))) {
        None => {
            select.cond_where(not_expired());
            select.and_where_option(covered);
        }
        Some(parts) => {
            let base = Condition::all().add(not_expired()).add_option(covered);
            select.and_where(SeaExpr::col(Csr::Id).eq(any(parts.member_ids(&base, PartWindow::Whole))));
        }
    }
    select.order_by(Csr::CreatedAt, Order::Asc);
    select
}

/// The box parts of a geoquery, or `None` when the read stays unsplit.
///
/// A reference with no EWKB spelling the store can bind leaves the read
/// unsplit: the preselect may only widen, and the typed judgement of each
/// registration read decides.
fn widened_on_encoding_failure(parts: Result<Option<GeometryParts>, RenderError>) -> Option<GeometryParts> {
    match parts {
        Ok(parts) => parts,
        Err(error) => {
            warn!(%error, "forwarded registrations are preselected without the geoquery, whose reference geometry cannot be bound");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::csr::{
        forwarding_preselect::{forwarding_preselect, widened_on_encoding_failure},
        geometry_parts::{GeometryParts, geometry_parts},
    };
    use andromeda_ngsi_ld_geometry::geometry::Geometry;
    use andromeda_ngsi_ld_query::{
        csr::expanded_entity_specification::ExpandedEntitySpecification,
        geo::compiled_geo_query::CompiledGeoQuery,
        name_stage::Expanded,
        type_selection::TypeSelection,
    };
    use andromeda_postgresql_encoding::ewkb::EwkbError;
    use andromeda_postgresql_query::{error::RenderError, judgement::Judgement};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use iri_rs::IriBuf;
    use sea_query::PostgresQueryBuilder;

    fn vehicle() -> TypeSelection<Expanded> {
        TypeSelection::single(IriBuf::new("https://example.org/Vehicle".to_owned()).expect("valid IRI").into())
    }

    fn madrid(georel: &str) -> CompiledGeoQuery {
        CompiledGeoQuery::new(
            georel.parse().expect("a valid georel"),
            serde_json::from_value::<Geometry>(serde_json::json!({"type": "Point", "coordinates": [-3.7, 40.4]})).expect("a valid point"),
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("a valid attribute name"),
        )
    }

    /// Clause 5.10.2.4: a registration declaring no `location` may serve any
    /// area and is read; one declaring it is read when its box meets the
    /// envelope of the 100 km around Madrid, the exact relation left to the
    /// typed judgement.
    #[test]
    fn a_forwarding_preselect_reads_the_unlocated_and_the_box_hit_registrations() {
        let vehicle = vehicle();
        let entities = [ExpandedEntitySpecification {
            entity_type: Some(&vehicle),
            ..ExpandedEntitySpecification::default()
        }];
        assert_statement_snapshot!(
            "forwarding-preselect-a-forwarding-preselect-reads-the-unlocated-and-the-box-hit-registrations",
            forwarding_preselect(&entities, Some(&madrid("near;maxDistance==100000")))
        );
    }

    #[test]
    fn a_forwarding_preselect_without_a_geo_query_is_the_coverage_alone() {
        let vehicle = vehicle();
        let entities = [ExpandedEntitySpecification {
            entity_type: Some(&vehicle),
            ..ExpandedEntitySpecification::default()
        }];
        assert_statement_snapshot!(
            "forwarding-preselect-a-forwarding-preselect-without-a-geo-query-is-the-coverage-alone",
            forwarding_preselect(&entities, None)
        );
    }

    /// `disjoint` matches arbitrarily far from the reference, so no box
    /// narrows the registrations it may reach and the read is the coverage
    /// alone.
    #[test]
    fn a_forwarding_preselect_under_a_disjoint_query_is_the_coverage_alone() {
        let vehicle = vehicle();
        let entities = [ExpandedEntitySpecification {
            entity_type: Some(&vehicle),
            ..ExpandedEntitySpecification::default()
        }];
        let unsplit = |geo| forwarding_preselect(&entities, geo).to_string(PostgresQueryBuilder);
        pretty_assertions::assert_eq!(unsplit(Some(&madrid("disjoint"))), unsplit(None));
    }

    /// A reference no EWKB spelling covers cannot be bound, so the read stays
    /// unsplit and keeps every registration the entities cover.
    #[test]
    fn an_unencodable_reference_reads_the_registrations_unsplit() {
        let unencodable = Err(RenderError::ReferenceGeometryEncoding(EwkbError::MeasuredCoordinates));
        assert!(widened_on_encoding_failure(unencodable).is_none());
    }

    #[test]
    fn an_encodable_reference_keeps_the_parts_its_box_test_splits() {
        let parts = geometry_parts(&madrid("within"), Judgement::BoxHits);
        let GeometryParts { absent, present } = widened_on_encoding_failure(parts).expect("a within query bounds the geometry");
        assert!(!absent.is_empty() && !present.is_empty());
    }
}
