//! An instance modified into the zone answers and one modified out of it does not.

use andromeda_test_suite::{
    broker,
    evolution_matcher::instance_id_at,
    identity_matcher::has_id,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    rectangle_polygon::rectangle_polygon,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Attribute,
        AttributeName,
        GeoProperty,
        NgsiLdMediaType,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
    query::{geoquery, temporal_query},
};

/// Pins: of two Vehicles each holding one location instance observed at 12:10, one outside a square 0.02 degree wide
/// and one inside it, a temporal geoquery within the square between 12:00 and 13:00 answers the second; once Modify
/// Attribute Instance moves the first inside the square and the second outside it, both at the same `observedAt`, the
/// same query answers the first alone: the geoquery is checked against the instances as they are now
/// Clause: 5.7.4.4, 5.6.14, 4.10
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9392_an_instance_modified_into_the_zone_answers_and_one_modified_out_of_it_does_not() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let moved_in_id = namespace.urn("Vehicle", "moved-in")?;
    let moved_out_id = namespace.urn("Vehicle", "moved-out")?;
    let location = "location".parse::<AttributeName>()?;
    let inside = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.5, 52.5)?)) };
    let outside = || -> Result<Shape> { Ok(Shape::Point(Position::try_new(4.6, 52.6)?)) };
    for (id, shape) in [(&moved_in_id, outside()?), (&moved_out_id, inside()?)] {
        let evolution = TemporalEntity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .geo_property("location", GeoProperty::builder(shape).observed_at("2026-03-03T12:10:00Z".parse()?))
            .build()?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let window = || -> Result<_> { Ok(temporal_query::between("2026-03-03T12:00:00Z".parse()?, "2026-03-03T13:00:00Z".parse()?)) };
    let zone = || rectangle_polygon(4.49, 52.49, 4.51, 52.51);
    let before = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(window()?)
        .geo_q(geoquery::within(zone()?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(before.items(), len(eq(1)));
    expect_that!(before.items(), nth(0, has_id(&moved_out_id)));
    for (id, shape) in [(&moved_in_id, inside()?), (&moved_out_id, outside()?)] {
        let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).temporal().retrieve(id).send().await?;
        let instance_id = instance_id_at(retrieved.body(), &location, 0)?;
        let replacement = Attribute::from(GeoProperty::builder(shape).observed_at("2026-03-03T12:10:00Z".parse()?).build()?);
        broker.temporal().modify_instance(id, &location, &instance_id, &replacement).send().await?;
    }
    let after = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(window()?)
        .geo_q(geoquery::within(zone()?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(after.items(), len(eq(1)));
    expect_that!(after.items(), nth(0, has_id(&moved_in_id)));
    Ok(())
}
