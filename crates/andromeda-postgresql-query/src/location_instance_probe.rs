//! A geo-query tested on one Entity's default `location` instances, looked up
//! by its key (clause 5.7.2.4): the hoisted default instance through the
//! location row's primary key, the `datasetId` instances through
//! `idx_ca_entity_geometry`.
//!
//! The probe reads the instances under the restrictions and aliases the
//! index-driven arms read them under and judges them by the same box test and
//! relation, so a probe and an arm cannot judge an instance differently. The
//! probe tests the box without its index, since an indexable box test lets
//! the planner AND a geometry `GiST` into each per-entity primary-key lookup. It reads no in-memory narrowing either: the
//! narrowing only names the entities the store re-verifies, and the probe
//! judges the entity's own instance exactly.

use crate::{
    attribute_instance_correlation::{existence_marker, instance_stored_geometry},
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_arm::ArmRelation,
    geo_predicate::restriction,
    geo_reference::GeoReference,
    standing_location_instances::{DEFAULT_ALIAS, INSTANCE_ALIAS, restrict_to_standing_dataset_instances, restrict_to_standing_default_instances},
    stored_geometry::BoxIndexing,
};
use andromeda_ngsi_ld_query::geo::compiled_geo_query::CompiledGeoQuery;
use andromeda_postgresql_schema::current::{CurrentAttributes, EntityLocation};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Alias, Condition, Expr as SeaExpr, ExprTrait, Query, SelectStatement};

/// Whether one of the `location` instances of the entity `rows` names meets
/// `geo` against `reference`: its hoisted default instance, or one of its
/// `datasetId` instances when the dictionary has recorded `location` under
/// `location_key`.
///
/// # Errors
///
/// Returns [`RenderError`] exactly as [`restriction`] does.
pub(crate) fn location_probe(
    geo: &CompiledGeoQuery,
    reference: &GeoReference<'_>,
    rows: &EntityRowRefs,
    location_key: Option<AttributeNameKey>,
) -> Result<Condition, RenderError> {
    let hoisted = default_instance_probe(geo, reference, rows)?;
    let named = location_key.map(|key| dataset_instance_probe(geo, reference, rows, key)).transpose()?;
    Ok(Condition::any().add(SeaExpr::exists(hoisted)).add_option(named.map(SeaExpr::exists)))
}

/// `SELECT 1` when the hoisted default instance of the entity `rows` names
/// meets `geo` against `reference`, read by its key.
fn default_instance_probe(geo: &CompiledGeoQuery, reference: &GeoReference<'_>, rows: &EntityRowRefs) -> Result<SelectStatement, RenderError> {
    let located = Alias::new(DEFAULT_ALIAS);
    let mut probe = Query::select();
    probe
        .expr(existence_marker())
        .from_as(rows.table(EntityLocation::Table), located.clone()) // clone: the alias names the relation and qualifies the correlation
        .and_where(SeaExpr::col((located, EntityLocation::EntityKey)).eq(rows.entity_key_column()));
    restrict_to_standing_default_instances(&mut probe, rows.standing());
    let stored = ArmRelation::LocationRow.stored(DEFAULT_ALIAS);
    probe.cond_where(restriction(&geo.georel, reference, &stored, BoxIndexing::Unindexed)?);
    Ok(probe.take())
}

/// `SELECT 1` when one of the `location` instances carrying a `datasetId` of
/// the entity `rows` names meets `geo` against `reference`, read by its key.
fn dataset_instance_probe(
    geo: &CompiledGeoQuery,
    reference: &GeoReference<'_>,
    rows: &EntityRowRefs,
    location_key: AttributeNameKey,
) -> Result<SelectStatement, RenderError> {
    let instance = Alias::new(INSTANCE_ALIAS);
    let mut probe = Query::select();
    probe
        .expr(existence_marker())
        .from_as(rows.table(CurrentAttributes::Table), instance.clone()) // clone: the alias names the relation and qualifies the correlation
        .and_where(SeaExpr::col((instance, CurrentAttributes::EntityKey)).eq(rows.entity_key_column()));
    restrict_to_standing_dataset_instances(&mut probe, location_key, rows.standing());
    probe.cond_where(restriction(
        &geo.georel,
        reference,
        &instance_stored_geometry(INSTANCE_ALIAS),
        BoxIndexing::Unindexed,
    )?);
    Ok(probe.take())
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_row_refs::EntityRowRefs,
        geo_reference::{GeoReference, ReferenceReading},
        location_instance_probe::location_probe,
    };
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry, positive_distance::PositiveDistance};
    use andromeda_ngsi_ld_query::geo::compiled_geo_query::CompiledGeoQuery;
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
    use sea_query::Query;
    use std::str::FromStr;

    /// Clause 5.7.2.4: the Entity matches when its hoisted default instance or
    /// one of its `datasetId` instances does, each looked up by the Entity's
    /// key and its box tested off the spatial index.
    #[test]
    fn a_probe_tests_the_hoisted_instance_or_a_dataset_instance_of_the_entity() {
        let point = serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [1.0, 2.0] })).expect("point parses");
        let geo = CompiledGeoQuery::new(
            GeoRel::Near {
                max_distance: Some(PositiveDistance::from_str("500").expect("positive distance")),
                min_distance: None,
            },
            point,
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
        );
        let probe = location_probe(
            &geo,
            &GeoReference::new(geo.geometry(), ReferenceReading::Inline),
            &EntityRowRefs::unaliased(None),
            Some(AttributeNameKey::from(9)),
        )
        .expect("renders");
        assert_statement_snapshot!(
            "location-instance-probe-a-probe-tests-the-hoisted-instance-or-a-dataset-instance-of-the-entity",
            Query::select().column(Entities::Id).from(Entities::Table).cond_where(probe).to_owned()
        );
    }
}
