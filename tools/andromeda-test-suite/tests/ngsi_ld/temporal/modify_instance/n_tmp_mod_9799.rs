//! An instance another write moves to a new dataset is modified while it moves.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    room_readings::Room,
    shared_instance::{HeldTemperatures, expect_held},
};
use futures::future::try_join;
use googletest::prelude::*;
use ngsi_ld::model::{Attribute, AttributeName, Input, InstanceId, Property};

/// How often the instance moves, each time to a `datasetId` its Attribute has not had.
const MOVES: i64 = 30;

/// Pins: a Room holds the temperature 0 of 08:00 under one `instanceId`. Thirty times, Create or Update Temporal
/// Evolution writes a temperature of 08:00 under that `instanceId` with a `datasetId` of its own while Modify Attribute
/// instance of the same `instanceId` writes the 100 of 09:00. Both requests succeed each time, and a last Modify
/// Attribute instance leaves the 200 of 10:00 as the one instance the Room holds
/// Clause: 4.5.2.2, 4.5.7, 5.6.11.4, 5.6.14.4
/// Recorded: the instance is there before, between and after the two writes in either order, so clause 5.6.14.4 gives no
/// reason to answer `ResourceNotFound`
#[gtest]
#[tokio::test]
async fn n_tmp_mod_9799_an_instance_is_modified_while_a_write_moves_it_to_another_dataset() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let temperature = "temperature".parse::<AttributeName>()?;
    let instance_id: InstanceId = namespace.urn_text("instance", 1).parse()?;
    let version = |value: i64, hour: u32| -> Result<Attribute<Input>> {
        let observed_at = format!("2026-11-06T{hour:02}:00:00Z").parse()?;
        Ok(Attribute::from(Property::builder(value).observed_at(observed_at).build()?))
    };
    HeldTemperatures::default().named(&instance_id, 0, 8)?.hold(&broker, &room).await?;
    let modified = version(100, 9)?;
    for number in 1..=MOVES {
        let moved = HeldTemperatures::default()
            .named(&instance_id, number, 8)?
            .within(&namespace.dataset_id("Dataset", number)?);
        let modification = async || -> Result<()> {
            broker
                .temporal()
                .modify_instance(&room.id, &temperature, &instance_id, &modified)
                .send()
                .await?;
            Ok(())
        };
        try_join(moved.hold(&broker, &room), modification()).await?;
    }
    broker
        .temporal()
        .modify_instance(&room.id, &temperature, &instance_id, &version(200, 10)?)
        .send()
        .await?;
    expect_held(&broker, &room, &[(200, 10, &instance_id)]).await
}
