//! A write under the instanceId a respond async create was given replaces the created instance.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    evolution_matcher::instance_id_where,
    namespace::Namespace,
    respond_async::{async_applied, respond_async},
    room_readings::Room,
    shared_instance::{HeldTemperatures, expect_held},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::BatchCreate},
    model::{AttributeName, Entity, Property},
};

/// How many Rooms the batch creates: the history of the last is applied after that of all the others.
const ROOMS: u32 = 500;

/// Pins: a Batch Entity Create of 500 Rooms with the temperature 1 of 08:00 is answered 201 with Preference-Applied:
/// respond-async. Create or Update Temporal Evolution then writes the temperature 2 of 09:00 into the last Room under
/// the `instanceId` a Retrieve Temporal Evolution gave the 1. The Room holds the 2 alone from then on, and so it does
/// once Delete Attribute instance has taken a temperature 3 of 10:00 written behind it
/// Clause: 4.5.2.2, 4.5.7, 5.6.12.4, 5.6.15.4, 5.7.3.4
/// Recorded: Prefer: respond-async on batch operations (IETF RFC 7240 section 4.1) queues the history the create adds;
/// a Retrieve answers what is queued, and a deletion of an instance applies what is queued for its Entity first
#[gtest]
#[tokio::test]
async fn a_tmp_cwh_9791_a_write_under_the_instance_id_of_a_queued_instance_replaces_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let temperature = "temperature".parse::<AttributeName>()?;
    let entities = (1..=ROOMS)
        .map(|number| {
            let room = Room::of(&namespace, number)?;
            Ok(Entity::builder()
                .id(room.id)
                .entity_type(room.entity_type)
                .property("temperature", Property::builder(1).observed_at("2026-11-06T08:00:00Z".parse()?))
                .build()?)
        })
        .collect::<Result<Vec<_>>>()?;
    let request = respond_async(broker.unchecked(&BatchCreate::builder().entities(&entities).build())?);
    expect_that!(&broker.send_unchecked(request).await, async_applied(StatusCode::CREATED));

    let room = Room::of(&namespace, ROOMS)?;
    let read = broker.with_accept(Accept::any()).temporal().retrieve(&room.id).send().await?;
    let created = instance_id_where(read.body(), &temperature, any_attribute().value(1))?;
    HeldTemperatures::default().named(&created, 2, 9)?.hold(&broker, &room).await?;
    expect_held(&broker, &room, &[(2, 9, &created)]).await?;

    let other = namespace.urn_text("instance", 1).parse()?;
    HeldTemperatures::default().named(&other, 3, 10)?.hold(&broker, &room).await?;
    broker.temporal().delete_instance(&room.id, &temperature, &other).send().await?;
    expect_held(&broker, &room, &[(2, 9, &created)]).await
}
