//! A located Entity moved several times is found where it went and not where it was.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Entity,
        EntityFragment,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
    query::geoquery,
};
use std::slice::from_ref;

/// Pins: after each of three moves made by Update Attributes, a `near;maxDistance==500` Query Entities around the
/// new position answers the Entity, and one around the position it left answers nothing
/// Clause: 4.10, 5.6.2, 5.7.2
/// Recorded: Andromeda extension, not v1.9.1: under the default `watermark` consistency the in-memory spatial index
/// takes in every move before a geo-query, so the store reads the Entity's new position however often it moves
#[gtest]
#[tokio::test]
async fn a_qry_geo_9001_a_located_entity_moved_several_times_is_found_where_it_went_and_not_where_it_was() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    // Each stop lies about 3.4 km east of the one before, so no 500 m circle holds two.
    let stops = [(13.40, 52.52), (13.45, 52.52), (13.50, 52.52), (13.55, 52.52)];
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .geo_property("location", Shape::Point(Position::try_new(stops[0].0, stops[0].1)?))
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    for window in stops.windows(2) {
        let (left_longitude, left_latitude) = window[0];
        let (longitude, latitude) = window[1];
        let moved = EntityFragment::builder()
            .geo_property("location", Shape::Point(Position::try_new(longitude, latitude)?))
            .build()?;
        broker.entities().update_attributes(&vehicle_id, &moved).send().await?.done()?;
        let there = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .geo_q(geoquery::near_max(500, Shape::Point(Position::try_new(longitude, latitude)?)))
            .entity_type(&vehicle_type)
            .send()
            .await?;
        expect_that!(there.items(), ids_in_order(from_ref(&vehicle_id)));
        let left = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .geo_q(geoquery::near_max(500, Shape::Point(Position::try_new(left_longitude, left_latitude)?)))
            .entity_type(&vehicle_type)
            .send()
            .await?;
        expect_that!(left.items(), is_empty());
    }
    Ok(())
}
