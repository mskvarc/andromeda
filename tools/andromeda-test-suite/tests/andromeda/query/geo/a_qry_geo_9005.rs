//! A located Entity with a datasetId location instance beside its default one answers geo-queries on both.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        EntityFragment,
        GeoProperty,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
    query::geoquery,
};
use std::slice::from_ref;

/// Pins: an Entity whose default `location` instance lies in one place and whose `location` instance carrying a
/// `datasetId` lies 3.4 km away is answered by a `near;maxDistance==500` Query Entities around either place, and,
/// once Update Attributes moved its default instance, around the new place and the `datasetId` instance's place
/// and not around the place the default instance left
/// Clause: 4.5.5, 4.10, 5.6.2, 5.7.2
/// Recorded: Andromeda extension, not v1.9.1: the default instance is held hoisted on a row of its own and the
/// `datasetId` instances on their attribute rows; a geo-query reads both, and the in-memory spatial index, which
/// holds the hoisted instance alone, only adds candidates
#[gtest]
#[tokio::test]
async fn a_qry_geo_9005_a_located_entity_with_a_dataset_id_location_instance_answers_geo_queries_on_both() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let drone_id = namespace.urn("Drone", 1)?;
    let drone_type = namespace.entity_type("Drone")?;
    let gps = namespace.dataset_id("Dataset", "gps")?;
    let default_place = || Position::try_new(13.40, 52.52);
    let dataset_place = || Position::try_new(13.45, 52.52);
    let moved_place = || Position::try_new(13.50, 52.52);
    let drone = Entity::builder()
        .id(drone_id.clone())
        .entity_type(drone_type.clone())
        .geo_property("location", Shape::Point(default_place()?))
        .geo_property("location", GeoProperty::builder(Shape::Point(dataset_place()?)).dataset_id(gps.clone()))
        .build()?;
    broker.entities().create(&drone).send().await?.done()?;
    for place in [default_place()?, dataset_place()?] {
        let page = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .geo_q(geoquery::near_max(500, Shape::Point(place)))
            .entity_type(&drone_type)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(from_ref(&drone_id)));
    }
    let moved = EntityFragment::builder().geo_property("location", Shape::Point(moved_place()?)).build()?;
    broker.entities().update_attributes(&drone_id, &moved).send().await?.done()?;
    for place in [moved_place()?, dataset_place()?] {
        let page = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .geo_q(geoquery::near_max(500, Shape::Point(place)))
            .entity_type(&drone_type)
            .send()
            .await?;
        expect_that!(page.items(), ids_in_order(from_ref(&drone_id)));
    }
    let left = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .geo_q(geoquery::near_max(500, Shape::Point(default_place()?)))
        .entity_type(&drone_type)
        .send()
        .await?;
    expect_that!(left.items(), is_empty());
    Ok(())
}
