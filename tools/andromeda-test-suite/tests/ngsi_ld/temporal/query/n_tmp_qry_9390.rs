//! A vehicle that left the zone before the window does not answer a temporal geo-query over it.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, nth::nth, outcome::Upserted, rectangle_polygon::rectangle_polygon};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        GeoProperty,
        NgsiLdMediaType,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
    query::{geoquery, temporal_query},
};

/// Pins: of two Vehicles, one inside a square 0.02 degree wide at 10:00 and outside it at 12:05, the other outside
/// at 10:00 and inside at 12:10, Query Temporal Evolution of Entities within the square between 12:00 and 13:00
/// answers the second alone: the geoquery is checked against the instances of the `GeoProperty` within the interval
/// the temporal query defines, and the first holds none inside the square there
/// Clause: 5.7.4.4, 4.10, 4.11
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9390_a_vehicle_that_left_the_zone_before_the_window_does_not_answer() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let left_id = namespace.urn("Vehicle", "left-before")?;
    let arrived_id = namespace.urn("Vehicle", "arrived-during")?;
    let inside = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.5, 52.5)?)) };
    let outside = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.6, 52.6)?)) };
    let left = TemporalEntity::builder()
        .id(left_id)
        .entity_type(vehicle_type.clone())
        .geo_property("location", GeoProperty::builder(inside()?).observed_at("2026-03-02T10:00:00Z".parse()?))
        .geo_property("location", GeoProperty::builder(outside()?).observed_at("2026-03-02T12:05:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&left).send().await?.created()?;
    let arrived = TemporalEntity::builder()
        .id(arrived_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property("location", GeoProperty::builder(outside()?).observed_at("2026-03-02T10:00:00Z".parse()?))
        .geo_property("location", GeoProperty::builder(inside()?).observed_at("2026-03-02T12:10:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&arrived).send().await?.created()?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::between("2026-03-02T12:00:00Z".parse()?, "2026-03-02T13:00:00Z".parse()?))
        .geo_q(geoquery::within(rectangle_polygon(4.49, 52.49, 4.51, 52.51)?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    expect_that!(page.items(), nth(0, has_id(&arrived_id)));
    Ok(())
}
