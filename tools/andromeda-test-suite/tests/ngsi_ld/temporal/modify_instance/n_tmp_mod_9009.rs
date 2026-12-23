//! An instance written again under its instance id is modified and deleted as one.

use andromeda_test_suite::{
    broker,
    minted_instance_id::minted_instance_id,
    namespace::Namespace,
    problem::problem,
    room_readings::Room,
    shared_instance::{HeldTemperatures, expect_held},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{Attribute, AttributeName, ErrorType, Property};

/// Pins: a Room holds the temperature 1 of 08:00 under an `instanceId` in the form Andromeda makes up, written again as
/// the 2 of 20:00, beside the 7 of 07:00. Modify Attribute instance of that `instanceId` leaves the 3 of 21:00 under it,
/// and Delete Attribute instance the 7 alone, after which deleting it again answers 404 `ResourceNotFound`. Written once
/// more under it, the temperature 4 of 22:00 stands beside the 7
/// Clause: 4.5.2.2, 4.5.7, 5.6.12.4, 5.6.14.4, 5.6.15.4
#[gtest]
#[tokio::test]
async fn n_tmp_mod_9009_an_instance_written_again_is_modified_and_deleted_as_one() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let temperature = "temperature".parse::<AttributeName>()?;
    let (other, instance_id) = (minted_instance_id(1)?, minted_instance_id(2)?);
    let held = HeldTemperatures::default;
    held().named(&other, 7, 7)?.named(&instance_id, 1, 8)?.hold(&broker, &room).await?;
    held().named(&instance_id, 2, 20)?.hold(&broker, &room).await?;
    expect_held(&broker, &room, &[(7, 7, &other), (2, 20, &instance_id)]).await?;

    let replacement = Attribute::from(Property::builder(3).observed_at("2026-11-06T21:00:00Z".parse()?).build()?);
    broker
        .temporal()
        .modify_instance(&room.id, &temperature, &instance_id, &replacement)
        .send()
        .await?;
    expect_held(&broker, &room, &[(7, 7, &other), (3, 21, &instance_id)]).await?;

    broker.temporal().delete_instance(&room.id, &temperature, &instance_id).send().await?;
    expect_held(&broker, &room, &[(7, 7, &other)]).await?;
    let gone = broker
        .with_responses()
        .temporal()
        .delete_instance(&room.id, &temperature, &instance_id)
        .send()
        .await;
    expect_that!(&gone, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound));

    held().named(&instance_id, 4, 22)?.hold(&broker, &room).await?;
    expect_held(&broker, &room, &[(7, 7, &other), (4, 22, &instance_id)]).await
}
