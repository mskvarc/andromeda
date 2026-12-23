//! An instance written twice behind a respond async create is held once.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    evolution_matcher::instance_id_where,
    minted_instance_id::minted_instance_id,
    namespace::Namespace,
    respond_async::{async_applied, respond_async},
    room_readings::Room,
    shared_instance::{HeldTemperatures, expect_held},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::BatchCreate},
    model::{AttributeName, Entity, InstanceId, Property},
};

/// Pins: Create or Update Temporal Evolution writes the temperature 2 of 09:00 and then the 3 of 10:00 under one
/// `instanceId`, straight after a Batch Entity Create of the Room answered 201 with Preference-Applied: respond-async of
/// the temperature 1 of 08:00. Retrieve Temporal Evolution answers the 1 and the 3, and so it does once Delete Attribute
/// instance has taken the 1, which leaves the 3 alone, for an `instanceId` of the client's own and for one in the form
/// Andromeda makes up
/// Clause: 4.3.1, 4.5.2.2, 4.5.7, 5.6.12.4, 5.6.15.4
/// Recorded: Prefer: respond-async on batch operations (IETF RFC 7240 section 4.1) queues the history the create adds;
/// the writes of the same Entity that follow are recorded behind it, and a deletion of an instance applies what is queued
/// first
#[gtest]
#[tokio::test]
async fn a_tmp_cwh_9035_an_instance_written_twice_behind_a_respond_async_create_is_held_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let temperature = "temperature".parse::<AttributeName>()?;
    let chosen = namespace.urn_text("instance", 1).parse::<InstanceId>()?;
    for (number, instance_id) in [(1, chosen), (2, minted_instance_id(1)?)] {
        let room = Room::of(&namespace, number)?;
        let entities = [Entity::builder()
            .id(room.id.clone())
            .entity_type(room.entity_type.clone())
            .property("temperature", Property::builder(1).observed_at("2026-11-06T08:00:00Z".parse()?))
            .build()?];
        let request = respond_async(broker.unchecked(&BatchCreate::builder().entities(&entities).build())?);
        expect_that!(&broker.send_unchecked(request).await, async_applied(StatusCode::CREATED));
        HeldTemperatures::default().named(&instance_id, 2, 9)?.hold(&broker, &room).await?;
        HeldTemperatures::default().named(&instance_id, 3, 10)?.hold(&broker, &room).await?;

        let read = broker.with_accept(Accept::any()).temporal().retrieve(&room.id).send().await?;
        let created = instance_id_where(read.body(), &temperature, any_attribute().value(1))?;
        expect_held(&broker, &room, &[(1, 8, &created), (3, 10, &instance_id)]).await?;
        broker.temporal().delete_instance(&room.id, &temperature, &created).send().await?;
        expect_held(&broker, &room, &[(3, 10, &instance_id)]).await?;
    }
    Ok(())
}
