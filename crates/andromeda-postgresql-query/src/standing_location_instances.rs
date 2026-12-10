//! The standing instances of an Entity's default `location`, as every read of
//! them restricts its scan: the hoisted default instance on the location row,
//! and the instances carrying a `datasetId` among the `current_attributes`
//! rows.
//!
//! An index-driven read of every Entity's instances and a probe of one
//! Entity's instances read them under these restrictions and these aliases,
//! so the two cannot disagree on which instances stand. Each restriction
//! excludes an instance past its own clause 4.22 `expiresAt`: the hoisted
//! instance through `entity_location.location_expires_at`, the default
//! instance's own expiry, and an instance row through its `expires_at`.

use crate::standing_instant::instant_of;
use andromeda_ngsi_ld_query::standing_instant::StandingInstant;
use andromeda_postgresql_schema::current::{CurrentAttributes, EntityLocation};
use andromeda_postgresql_stored_form::{default_instance::is_named_instance, expiry::unexpired, hoisted_instance::is_unhoisted};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Alias, Expr as SeaExpr, ExprTrait, SelectStatement};

/// Alias a read of the hoisted default instance reads `entity_location` under.
pub(crate) const DEFAULT_ALIAS: &str = "geo_default";

/// Alias a read of the `datasetId` instances reads `current_attributes`
/// under.
pub(crate) const INSTANCE_ALIAS: &str = "geo_location_instance";

/// Restrict `scan`, which reads `entity_location` under [`DEFAULT_ALIAS`], to
/// the hoisted default instances that stand at `standing`.
pub(crate) fn restrict_to_standing_default_instances(scan: &mut SelectStatement, standing: StandingInstant) {
    // Clause 4.22: the hoisted default instance matches only while it stands.
    scan.and_where(unexpired(
        SeaExpr::col((Alias::new(DEFAULT_ALIAS), EntityLocation::LocationExpiresAt)),
        instant_of(standing),
    ));
}

/// Restrict `scan`, which reads `current_attributes` under
/// [`INSTANCE_ALIAS`], to the `location` instances carrying a `datasetId`
/// that hold a geometry and stand at `standing`.
pub(crate) fn restrict_to_standing_dataset_instances(scan: &mut SelectStatement, location_key: AttributeNameKey, standing: StandingInstant) {
    let instance = Alias::new(INSTANCE_ALIAS);
    scan.and_where(SeaExpr::col((instance.clone(), CurrentAttributes::AttributeNameKey)).eq(location_key.get())) // clone: the alias qualifies every column
        .and_where(is_named_instance(SeaExpr::col((instance.clone(), CurrentAttributes::DatasetKey))))
        .and_where(unexpired(SeaExpr::col((instance.clone(), CurrentAttributes::ExpiresAt)), instant_of(standing)))
        // With the `datasetId` test, the predicate the partial
        // `idx_ca_dataset_value_geometry` is restricted by.
        .and_where(SeaExpr::col((instance.clone(), CurrentAttributes::ValueGeometry)).is_not_null())
        // A hoisted row carries no `datasetId`, so the mark excludes none of
        // these; stated, it is the rest of the predicate of
        // `idx_ca_entity_geometry`, which the probe reads.
        .and_where(is_unhoisted(SeaExpr::col((instance, CurrentAttributes::IsHoisted))));
}

#[cfg(test)]
mod tests {
    use crate::standing_location_instances::{DEFAULT_ALIAS, INSTANCE_ALIAS, restrict_to_standing_dataset_instances, restrict_to_standing_default_instances};
    use andromeda_ngsi_ld_query::standing_instant::StandingInstant;
    use andromeda_postgresql_schema::current::{CurrentAttributes, EntityLocation};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
    use sea_query::{Alias, Query};

    #[test]
    fn a_standing_hoisted_instance_is_unexpired_when_read() {
        let mut scan = Query::select();
        scan.column((Alias::new(DEFAULT_ALIAS), EntityLocation::EntityKey))
            .from_as(EntityLocation::Table, Alias::new(DEFAULT_ALIAS));
        restrict_to_standing_default_instances(&mut scan, StandingInstant::WhenRead);
        assert_statement_snapshot!("standing-location-instances-a-standing-hoisted-instance-is-unexpired-when-read", scan);
    }

    #[test]
    fn a_standing_dataset_instance_is_an_unexpired_unhoisted_located_named_instance_of_location() {
        let mut scan = Query::select();
        scan.column((Alias::new(INSTANCE_ALIAS), CurrentAttributes::EntityKey))
            .from_as(CurrentAttributes::Table, Alias::new(INSTANCE_ALIAS));
        restrict_to_standing_dataset_instances(&mut scan, AttributeNameKey::from(9), StandingInstant::WhenRead);
        assert_statement_snapshot!(
            "standing-location-instances-a-standing-dataset-instance-is-an-unexpired-unhoisted-located-named-instance-of-location",
            scan
        );
    }
}
