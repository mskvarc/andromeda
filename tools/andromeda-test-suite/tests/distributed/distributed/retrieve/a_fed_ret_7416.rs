//! The Linked Entities five holders answer at once read in the order the root names them.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    identity_matcher::has_id,
    linked_holders::{Holder, LinkedApi, LinkedHolders},
    namespace::Namespace,
};
use googletest::prelude::*;
use ngsi_ld::http::headers::Accept;

/// Pins: a flat Retrieve Entity with `joinLevel` 1 on broker A of a root naming with `objectType` five Buildings held by
/// brokers B to F, each reached through a relay that holds a request until the relays hold five and then 1 s for the
/// first named and 200 ms less for every next one, answers the root and then the five Buildings in the order the root
/// names them, and the relays held the five requests at once
/// Clause: 4.5.23, 4.5.23.1, 6.3.21
/// Recorded: Andromeda choice, not v1.9.1: clause 4.5.23 fixes what the result holds and not how it is fetched, so the
/// holders of one level are asked at once, at most `federation.forwarding.max_concurrent` of them, and their answers
/// are kept in the order the root names them
#[gtest]
#[tokio::test]
async fn a_fed_ret_7416_the_linked_entities_five_holders_answer_at_once_read_in_the_order_the_root_names_them() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let world = LinkedHolders::hold(
        &broker,
        &namespace,
        LinkedApi::Core,
        5,
        [
            Holder::after(BrokerRole::B, 1_000),
            Holder::after(BrokerRole::C, 800),
            Holder::after(BrokerRole::D, 600),
            Holder::after(BrokerRole::E, 400),
            Holder::after(BrokerRole::F, 200),
        ],
    )
    .await?;
    let retrieved = broker
        .with_accept(Accept::any())
        .entities()
        .retrieve_flattened(&world.root)
        .entity_type(&world.building_type)
        .join_level(1.try_into()?)
        .send()
        .await?;
    expect_that!(
        retrieved.body().as_slice(),
        elements_are![
            has_id(&world.root),
            has_id(&world.targets[0]),
            has_id(&world.targets[1]),
            has_id(&world.targets[2]),
            has_id(&world.targets[3]),
            has_id(&world.targets[4])
        ]
    );
    expect_that!(world.in_flight.peak(), eq(5));
    Ok(())
}
