//! Deleting the only instance in the zone drops the vehicle from a temporal geo-query.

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
        AttributeName,
        GeoProperty,
        NgsiLdMediaType,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
    query::{geoquery, temporal_query},
};

/// Pins: a Vehicle holding a location instance inside a square 0.02 degree wide at 12:05 and one outside it at 12:20
/// answers a temporal geoquery within the square between 12:00 and 13:00, and once Delete Attribute Instance removes
/// the instance inside the square it no longer does: the deleted instance is gone from the instances the geoquery is
/// checked against
/// Clause: 5.7.4.4, 5.6.15, 4.10
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9393_deleting_the_only_instance_in_the_zone_drops_the_vehicle() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", "deleted-inside")?;
    let location = "location".parse::<AttributeName>()?;
    let inside = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_new(4.5, 52.5)?)).observed_at("2026-03-04T12:05:00Z".parse()?),
        )
        .build()?;
    broker.temporal().create_or_update(&inside).send().await?.created()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    let inside_instance = instance_id_at(retrieved.body(), &location, 0)?;
    let outside = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_new(4.6, 52.6)?)).observed_at("2026-03-04T12:20:00Z".parse()?),
        )
        .build()?;
    broker.temporal().add_attributes(&vehicle_id, &outside.attributes).send().await?;
    let window = || -> Result<_> { Ok(temporal_query::between("2026-03-04T12:00:00Z".parse()?, "2026-03-04T13:00:00Z".parse()?)) };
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
    expect_that!(before.items(), nth(0, has_id(&vehicle_id)));
    broker.temporal().delete_instance(&vehicle_id, &location, &inside_instance).send().await?;
    let after = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(window()?)
        .geo_q(geoquery::within(zone()?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(after.items(), len(eq(0)));
    Ok(())
}
