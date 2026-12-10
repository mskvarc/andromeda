//! A located Entity whose type changes is found by a typed geo-query under its new type alone.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
    query::geoquery,
};
use std::slice::from_ref;

/// Pins: once Replace Entity gave a located Entity another type and the same `location`, a typed
/// `near;maxDistance==500` Query Entities answers it under the new type and nothing under the old one
/// Clause: 4.10, 4.17, 5.6.18, 5.7.2
/// Recorded: Andromeda extension, not v1.9.1: the in-memory spatial index files each Entity under its types, and
/// under the default `watermark` consistency it takes in a type change before a geo-query
#[gtest]
#[tokio::test]
async fn a_qry_geo_9003_a_located_entity_whose_type_changes_is_found_by_a_typed_geo_query_under_its_new_type_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let unit_id = namespace.urn("Unit", 1)?;
    let crane_type = namespace.entity_type("Crane")?;
    let truck_type = namespace.entity_type("Truck")?;
    let here = || Position::try_new(13.40, 52.52);
    let crane = Entity::builder()
        .id(unit_id.clone())
        .entity_type(crane_type.clone())
        .geo_property("location", Shape::Point(here()?))
        .build()?;
    broker.entities().create(&crane).send().await?.done()?;
    let as_crane = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .geo_q(geoquery::near_max(500, Shape::Point(here()?)))
        .entity_type(&crane_type)
        .send()
        .await?;
    expect_that!(as_crane.items(), ids_in_order(from_ref(&unit_id)));
    let truck = Entity::builder()
        .id(unit_id.clone())
        .entity_type(truck_type.clone())
        .geo_property("location", Shape::Point(here()?))
        .build()?;
    broker.entities().replace(&truck).send().await?.done()?;
    let under_new_type = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .geo_q(geoquery::near_max(500, Shape::Point(here()?)))
        .entity_type(&truck_type)
        .send()
        .await?;
    expect_that!(under_new_type.items(), ids_in_order(from_ref(&unit_id)));
    let under_old_type = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .geo_q(geoquery::near_max(500, Shape::Point(here()?)))
        .entity_type(&crane_type)
        .send()
        .await?;
    expect_that!(under_old_type.items(), is_empty());
    Ok(())
}
