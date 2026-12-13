//! A broker fetching two Linked Entities at once never holds more of one level in flight.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    identity_matcher::has_id,
    linked_holders::{Holder, LinkedApi, LinkedHolders},
    namespace::Namespace,
};
use googletest::prelude::*;
use ngsi_ld::http::headers::Accept;

/// Pins: a flat Retrieve Entity with `joinLevel` 1 on broker F, whose `federation.forwarding.max_concurrent` is 2, of a
/// root naming with `objectType` five Buildings held by brokers A to E, each reached through a relay that holds a
/// request until the relays hold two and then 1 s, answers the root and the five Buildings in the order the root names
/// them, and the relays held two requests at once and never more
/// Clause: 4.5.23, 4.5.23.1, 6.3.21
/// Recorded: Andromeda choice, not v1.9.1: the holders of one level are asked at once, at most
/// `federation.forwarding.max_concurrent` of them
#[gtest]
#[tokio::test]
async fn a_fed_ret_7418_a_broker_fetching_two_linked_entities_at_once_never_holds_more_of_one_level_in_flight() -> Result<()> {
    let namespace = Namespace::fresh();
    let bounded = broker::client(BrokerRole::F)?;
    let world = LinkedHolders::hold(
        &bounded,
        &namespace,
        LinkedApi::Core,
        2,
        [
            Holder::after(BrokerRole::Front, 1_000),
            Holder::after(BrokerRole::B, 1_000),
            Holder::after(BrokerRole::C, 1_000),
            Holder::after(BrokerRole::D, 1_000),
            Holder::after(BrokerRole::E, 1_000),
        ],
    )
    .await?;
    let retrieved = bounded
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
    expect_that!(world.in_flight.peak(), eq(2));
    Ok(())
}
