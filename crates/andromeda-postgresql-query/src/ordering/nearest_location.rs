//! The hoisted default `location` as a page sorted by distance from an
//! `orderFrom` reference reads it (clause 4.23.1): in the order of its spatial
//! index, nearest first, narrowed to the Entities within a distance, and
//! narrowed to those a geo-query on `location` can reach.
//!
//! All are spelled on the box the index keys, `COALESCE(location_reach,
//! location)`, beside `location IS NOT NULL`, the restriction the partial
//! index is built on, which the planner proves from no box test.

use crate::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_predicate::relation_expression,
    geo_reference::GeoReference,
    ordering::{horizon_envelope::HorizonEnvelope, order_geography::hoisted_location_distance},
    standing_instant::instant_of,
    stored_geometry::{BoxIndexing, StoredGeometry, box_test},
};
use andromeda_ngsi_ld_geometry::{distance_horizon::DistanceHorizon, geo_rel::GeoRel};
use andromeda_postgresql_encoding::ewkb::encode;
use andromeda_postgresql_schema::current::EntityLocation;
use andromeda_postgresql_seaquery::literal::int_literal;
use andromeda_postgresql_stored_form::expiry::unexpired;
use sea_query::{Alias, Condition, Expr, ExprTrait, Query, SimpleExpr};

/// Alias the probe of the location row of an Entity a page reads reads
/// `entity_location` under.
const WITHIN_HORIZON_ALIAS: &str = "located_within_horizon";

/// The hoisted `location` of the location row `rows` names, stored already
/// repaired beside its great-circle reach.
fn hoisted(rows: &EntityRowRefs) -> StoredGeometry {
    StoredGeometry::valid(
        rows.location_column(EntityLocation::LocationReach),
        rows.location_column(EntityLocation::Location),
    )
}

/// `location IS NOT NULL` on the location row `rows` names: the Entities the
/// hoisted location's spatial index holds.
#[must_use]
pub fn located(rows: &EntityRowRefs) -> SimpleExpr {
    rows.location_column(EntityLocation::Location).is_not_null()
}

/// The location rows `rows` names whose hoisted location stands at their
/// standing instant (clause 4.22): located, its `expiresAt` not passed. The
/// `location` ordering measures these and no other.
#[must_use]
pub fn standing_location(rows: &EntityRowRefs) -> SimpleExpr {
    located(rows).and(unexpired(rows.location_column(EntityLocation::LocationExpiresAt), instant_of(rows.standing())))
}

/// The key a read sorts the location rows `rows` names by to take them from the
/// hoisted location's spatial index nearest `reference` first.
///
/// The key is a planar distance in degrees between boxes, which orders the
/// read and decides nothing.
///
/// # Errors
///
/// Returns [`RenderError::ReferenceGeometryEncoding`] when the reference has
/// no EWKB spelling the store can bind.
pub fn nearest_location_order(rows: &EntityRowRefs, reference: &GeoReference<'_>) -> Result<SimpleExpr, RenderError> {
    Ok(hoisted(rows).indexed_box().nearest_first(&reference.encoded()?))
}

/// The distance the `location` ordering measures for the location row `rows`
/// names, from `reference` ([`hoisted_location_distance`]).
///
/// # Errors
///
/// Returns [`RenderError::ReferenceGeometryEncoding`] when the reference has
/// no EWKB spelling the store can bind.
pub fn nearest_location_distance(rows: &EntityRowRefs, reference: &GeoReference<'_>) -> Result<SimpleExpr, RenderError> {
    let ewkb = encode(reference.geometry().form())?.to_vec();
    Ok(hoisted_location_distance(rows, &ewkb, reference.reading()))
}

/// The Entities `rows` names whose hoisted location may lie within the
/// horizon of `envelope`: their location row, probed by key, is located with
/// a box meeting the envelope. Every Entity whose `location` ordering measures
/// at most the horizon passes. `None` for a reference with no coordinates.
///
/// The test is an `EXISTS` the planner may turn into a semi-join, so the
/// spatial index can drive the read of the page.
#[must_use]
pub fn location_within_horizon(rows: &EntityRowRefs, envelope: &HorizonEnvelope<'_>) -> Option<Condition> {
    let alias = Alias::new(WITHIN_HORIZON_ALIAS);
    let probed = rows.clone().located_by(alias.clone()); // clone: the probe reads the same branch and standing beside the page's own rows
    let boxed = envelope.box_test(&hoisted(&probed).indexed_box())?;
    let probe = Query::select()
        .expr(int_literal(1))
        .from_as(rows.table(EntityLocation::Table), alias)
        .and_where(probed.location_column(EntityLocation::EntityKey).eq(rows.entity_key_column()))
        .and_where(located(&probed))
        .and_where(boxed)
        .take();
    Some(Condition::all().add(Expr::exists(probe)))
}

/// The box test of `georel` against `reference` on the hoisted location of
/// the location row `rows` names, read through its spatial index
/// ([`box_test`]): every hoisted default instance meeting the relation
/// passes. `None` when no box bounds what the relation matches.
///
/// The test reads the default instance alone, so an Entity matching through a
/// `datasetId` instance of `location` alone may fail it.
#[must_use]
pub fn location_in_reach(rows: &EntityRowRefs, georel: &GeoRel, reference: &GeoReference<'_>) -> Option<SimpleExpr> {
    box_test(georel, reference, &hoisted(rows).indexed_box(), BoxIndexing::Indexed)
}

/// `georel` against `reference` judged on the hoisted location of the location
/// row `rows` names, as the hoisted arm of a geo-query's semi-join judges the
/// instance ([`relation_expression`]).
///
/// The test reads the default instance alone, so an Entity matching through a
/// `datasetId` instance of `location` alone may fail it.
///
/// # Errors
///
/// Fails as [`relation_expression`] does: a reference with no EWKB spelling,
/// or `georel=near` naming no distance.
pub fn location_meets(rows: &EntityRowRefs, georel: &GeoRel, reference: &GeoReference<'_>) -> Result<SimpleExpr, RenderError> {
    relation_expression(georel, &hoisted(rows), reference)
}

/// Whether `distance`, a distance the `location` ordering measured, lies
/// within `horizon`; `NULL` where it measured none.
#[must_use]
pub fn distance_within_horizon(distance: SimpleExpr, horizon: DistanceHorizon) -> SimpleExpr {
    distance.lte(horizon.metres())
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_row_refs::EntityRowRefs,
        geo_reference::{GeoReference, ReferenceReading},
        ordering::{
            horizon_envelope::HorizonEnvelope,
            nearest_location::{distance_within_horizon, location_in_reach, location_within_horizon, nearest_location_order, standing_location},
        },
    };
    use andromeda_ngsi_ld_geometry::{distance_horizon::DistanceHorizon, geo_rel::GeoRel, geometry::Geometry, positive_distance::PositiveDistance};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, Query};
    use std::str::FromStr;

    fn point(longitude: f64, latitude: f64) -> Geometry {
        serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [longitude, latitude] })).expect("point parses")
    }

    fn nearest() -> EntityRowRefs {
        EntityRowRefs::aliased(None, Alias::new("nearest"), Alias::new("nearest_search")).located_by(Alias::new("nearest"))
    }

    #[test]
    fn the_nearest_order_reads_the_location_row_box_it_is_given() {
        let reference = point(14.5, 46.05);
        let order = nearest_location_order(&nearest(), &GeoReference::new(&reference, ReferenceReading::Inline)).expect("encodes");
        assert_statement_snapshot!(
            "nearest-location-the-nearest-order-reads-the-location-row-box-it-is-given",
            Query::select().expr(order).to_owned()
        );
    }

    #[test]
    fn a_standing_location_is_located_and_unexpired() {
        assert_statement_snapshot!(
            "nearest-location-a-standing-location-is-located-and-unexpired",
            Query::select().and_where(standing_location(&nearest())).to_owned()
        );
    }

    #[test]
    fn a_location_within_a_horizon_is_located_and_meets_its_envelope() {
        let reference = point(14.5, 46.05);
        let horizon = DistanceHorizon::try_from(812.0).expect("a horizon");
        let within = location_within_horizon(
            &EntityRowRefs::unaliased(None),
            &HorizonEnvelope::new(GeoReference::new(&reference, ReferenceReading::Inline), horizon),
        )
        .expect("a point has coordinates");
        assert_statement_snapshot!(
            "nearest-location-a-location-within-a-horizon-is-located-and-meets-its-envelope",
            Query::select().cond_where(within).to_owned()
        );
    }

    #[test]
    fn a_location_in_the_reach_of_near_meets_the_envelope_of_its_distance() {
        let reference = point(14.5, 46.05);
        let near = GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str("1000").expect("positive distance")),
            min_distance: None,
        };
        let reach = location_in_reach(&nearest(), &near, &GeoReference::new(&reference, ReferenceReading::Inline)).expect("a bounded reach");
        assert_statement_snapshot!(
            "nearest-location-a-location-in-the-reach-of-near-meets-the-envelope-of-its-distance",
            Query::select().and_where(reach).to_owned()
        );
    }

    /// `near` naming no distance bounds nothing.
    #[test]
    fn a_relation_no_box_bounds_has_no_location_reach() {
        let reference = point(14.5, 46.05);
        let unbounded = GeoRel::Near {
            max_distance: None,
            min_distance: None,
        };
        assert!(location_in_reach(&nearest(), &unbounded, &GeoReference::new(&reference, ReferenceReading::Inline)).is_none());
    }

    #[test]
    fn a_distance_within_a_horizon_binds_the_horizon_in_metres() {
        let horizon = DistanceHorizon::try_from(812.0).expect("a horizon");
        assert_statement_snapshot!(
            "nearest-location-a-distance-within-a-horizon-binds-the-horizon-in-metres",
            Query::select()
                .expr(distance_within_horizon(Expr::col((Alias::new("page"), Alias::new("sort_0"))), horizon))
                .to_owned()
        );
    }
}
