//! A type a Core write gives an entity selects its temporal evolution.

use andromeda_test_suite::{broker, evolution_matcher::has_evolution, namespace::Namespace, outcome::Done, room_readings::Room};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, NgsiLdMediaType, Property},
    query::temporal_query,
};

/// Pins: over a Room created with the temperature 1 of 08:00, Merge Entity with the type `Hall` and no other member
/// answers 204, and Query Temporal Evolution of Entities of type `Hall` answers the Room with its one temperature
/// Clause: 4.3.1, 4.5.6, 5.6.17.4, 5.7.4.4
/// Recorded: clause 4.3.1 leaves it to the broker whether a Core API write updates the Temporal Evolution ("should
/// consider updating"); clause 5.7.4.4 selects an Entity by the types of its Temporal Evolution, so a type is recorded
/// with the write that adds it and not with the next change of an Attribute
#[gtest]
#[tokio::test]
async fn a_tmp_cwh_9798_a_type_a_merge_adds_alone_selects_the_evolution() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let hall_type = namespace.entity_type("Hall")?;
    let entity = Entity::builder()
        .id(room.id.clone())
        .entity_type(room.entity_type)
        .property("temperature", Property::builder(1).observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    broker.entities().create(&entity).send().await?.done()?;
    let fragment = EntityFragment::builder().entity_type(hall_type.clone()).build()?;
    broker.entities().merge(&room.id, &fragment).send().await?.done()?;
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
        .entity_type(&hall_type)
        .send()
        .await?;
    expect_that!(page.items(), elements_are![has_evolution("temperature", len(eq(1)))]);
    Ok(())
}
