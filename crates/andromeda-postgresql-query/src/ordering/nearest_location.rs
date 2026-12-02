//! The hoisted default `location` as a page sorted by distance from an
//! `orderFrom` reference reads it (clause 4.23.1): in the order of its spatial
//! index, nearest first, and narrowed to the Entities within a distance.
//!
//! Both are spelled on the box the index keys, `COALESCE(location_reach,
//! location)`, beside `location IS NOT NULL`, the restriction the partial
//! index is built on, which the planner proves from no box test.

use crate::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_reference::GeoReference,
    ordering::order_geography::hoisted_location_distance,
    standing_instant::instant_of,
    stored_geometry::{StoredGeometry, horizon_box_test},
};
use andromeda_ngsi_ld_geometry::distance_horizon::DistanceHorizon;
use andromeda_postgresql_encoding::ewkb::encode;
use andromeda_postgresql_schema::current::EntitySearch;
use andromeda_postgresql_stored_form::expiry::unexpired;
use sea_query::{Condition, ExprTrait, SimpleExpr};

/// The hoisted `location` of the search row `rows` names, stored already
/// repaired beside its great-circle reach.
fn hoisted(rows: &EntityRowRefs) -> StoredGeometry {
    StoredGeometry::valid(rows.search_column(EntitySearch::LocationReach), rows.search_column(EntitySearch::Location))
}

/// `location IS NOT NULL` on the search row `rows` names: the Entities the
/// hoisted location's spatial index holds.
#[must_use]
pub fn located(rows: &EntityRowRefs) -> SimpleExpr {
    rows.search_column(EntitySearch::Location).is_not_null()
}

/// The search rows `rows` names whose hoisted location stands at their
/// standing instant (clause 4.22): located, its `expiresAt` not passed. The
/// `location` ordering measures these and no other.
#[must_use]
pub fn standing_location(rows: &EntityRowRefs) -> SimpleExpr {
    located(rows).and(unexpired(rows.search_column(EntitySearch::LocationExpiresAt), instant_of(rows.standing())))
}

/// The key a read sorts the search rows `rows` names by to take them from the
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

/// The distance the `location` ordering measures for the search row `rows`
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

/// The search rows `rows` names whose hoisted location may lie within
/// `horizon` of `reference`: located, with a box meeting the envelope of the
/// horizon. Every Entity whose `location` ordering measures at most `horizon`
/// passes. `None` for a reference with no coordinates.
#[must_use]
pub fn location_within_horizon(rows: &EntityRowRefs, reference: &GeoReference<'_>, horizon: DistanceHorizon) -> Option<Condition> {
    horizon_box_test(reference, horizon, &hoisted(rows).indexed_box()).map(|boxed| Condition::all().add(located(rows)).add(boxed))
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
        ordering::nearest_location::{distance_within_horizon, location_within_horizon, nearest_location_order, standing_location},
    };
    use andromeda_ngsi_ld_geometry::{distance_horizon::DistanceHorizon, geometry::Geometry};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, Query};

    fn point(longitude: f64, latitude: f64) -> Geometry {
        serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [longitude, latitude] })).expect("point parses")
    }

    fn nearest() -> EntityRowRefs {
        EntityRowRefs::aliased(None, Alias::new("nearest"), Alias::new("nearest"))
    }

    #[test]
    fn the_nearest_order_reads_the_search_row_box_it_is_given() {
        let reference = point(14.5, 46.05);
        let order = nearest_location_order(&nearest(), &GeoReference::new(&reference, ReferenceReading::Inline)).expect("encodes");
        assert_statement_snapshot!(
            "nearest-location-the-nearest-order-reads-the-search-row-box-it-is-given",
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
            &GeoReference::new(&reference, ReferenceReading::Inline),
            horizon,
        )
        .expect("a point has coordinates");
        assert_statement_snapshot!(
            "nearest-location-a-location-within-a-horizon-is-located-and-meets-its-envelope",
            Query::select().cond_where(within).to_owned()
        );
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
