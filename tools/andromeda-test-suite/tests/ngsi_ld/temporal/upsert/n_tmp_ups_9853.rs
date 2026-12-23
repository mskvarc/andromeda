//! A history copied twice is held once.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    evolution_matcher::instance_id_where,
    namespace::Namespace,
    room_readings::{Reading, Room},
    shared_instance::{HeldTemperatures, expect_held},
};
use googletest::prelude::*;
use ngsi_ld::http::headers::Accept;

/// Pins: a Room holds two temperatures without an `instanceId` of the client's, 1 at 08:00 and 2 at 20:00, and answers the
/// ones the broker gave them. Create or Update Temporal Evolution writes both under those into a second Room, and writes
/// them again with 5 in place of the 1, which leaves the 5 and the 2 there. Written so into the first Room, whose broker
/// gave them the identifiers, it leaves the same two
/// Clause: 4.5.2.2, 4.5.7, 5.6.11.4, 5.6.12.4
#[gtest]
#[tokio::test]
async fn n_tmp_ups_9853_a_history_copied_twice_is_held_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let (original, copy) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
    original
        .hold(&broker, &[Reading::new("temperature", 1, 8), Reading::new("temperature", 2, 20)])
        .await?;
    let read = broker.with_accept(Accept::any()).temporal().retrieve(&original.id).send().await?;
    let given = |value: i64| instance_id_where(read.body(), &"temperature".parse()?, any_attribute().value(value)).or_fail();
    let (morning, evening) = (given(1)?, given(2)?);
    let history = |first: i64| HeldTemperatures::default().named(&morning, first, 8)?.named(&evening, 2, 20);

    history(1)?.hold(&broker, &copy).await?;
    expect_held(&broker, &copy, &[(1, 8, &morning), (2, 20, &evening)]).await?;
    for room in [&copy, &original] {
        history(5)?.hold(&broker, room).await?;
        expect_held(&broker, room, &[(5, 8, &morning), (2, 20, &evening)]).await?;
    }
    Ok(())
}
