//! An Entity that loses its location leaves geo answers and comes back with a new one.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        AttributeName,
        Entity,
        EntityFragment,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
    query::geoquery,
};
use std::slice::from_ref;

/// Pins: a `near;maxDistance==500` Query Entities answers a located Entity, answers nothing once Delete Attribute
/// removed its `location`, and answers it again once Append Attributes gave it a `location` there again
/// Clause: 4.10, 5.6.3, 5.6.5, 5.7.2
/// Recorded: Andromeda extension, not v1.9.1: under the default `watermark` consistency the in-memory spatial index
/// takes in that the Entity left and came back, so neither answer depends on when the index was last rebuilt
#[gtest]
#[tokio::test]
async fn a_qry_geo_9002_an_entity_that_loses_its_location_leaves_geo_answers_and_comes_back_with_a_new_one() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let beacon_id = namespace.urn("Beacon", 1)?;
    let beacon_type = namespace.entity_type("Beacon")?;
    let here = || Position::try_new(13.40, 52.52);
    let beacon = Entity::builder()
        .id(beacon_id.clone())
        .entity_type(beacon_type.clone())
        .property("battery", 80)
        .geo_property("location", Shape::Point(here()?))
        .build()?;
    broker.entities().create(&beacon).send().await?.done()?;
    let located = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .geo_q(geoquery::near_max(500, Shape::Point(here()?)))
        .entity_type(&beacon_type)
        .send()
        .await?;
    expect_that!(located.items(), ids_in_order(from_ref(&beacon_id)));
    broker
        .entities()
        .delete_attribute(&beacon_id, &"location".parse::<AttributeName>()?)
        .send()
        .await?
        .done()?;
    let gone = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .geo_q(geoquery::near_max(500, Shape::Point(here()?)))
        .entity_type(&beacon_type)
        .send()
        .await?;
    expect_that!(gone.items(), is_empty());
    let back = EntityFragment::builder().geo_property("location", Shape::Point(here()?)).build()?;
    broker.entities().append_attributes(&beacon_id, &back).send().await?.done()?;
    let returned = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .geo_q(geoquery::near_max(500, Shape::Point(here()?)))
        .entity_type(&beacon_type)
        .send()
        .await?;
    expect_that!(returned.items(), ids_in_order(from_ref(&beacon_id)));
    Ok(())
}
