//! An inline join nests under each Relationship the Linked Entity its holder answered, whichever answered first.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    identity_matcher::has_id,
    linked_entity::linked_entities,
    linked_holders::{Holder, LinkedApi, LinkedHolders},
    namespace::Namespace,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::InlineJoin},
    model::NgsiLdMediaType,
};

/// Pins: an inline Retrieve Entity with `joinLevel` 1 on broker A of a root whose Relationships `link1` to `link5` name
/// with `objectType` Buildings held by brokers B to F, each reached through a relay that holds a request until the
/// relays hold five and then 1 s for the first named and 200 ms less for every next one, nests under `link<n>` the
/// Building it names, and the relays held the five requests at once
/// Clause: 4.5.23, 4.5.23.1, 4.5.23.2
/// Recorded: Andromeda choice, not v1.9.1: clause 4.5.23 fixes what the result holds and not how it is fetched, so the
/// holders of one level are asked at once, at most `federation.forwarding.max_concurrent` of them
#[gtest]
#[tokio::test]
async fn a_fed_ret_7417_an_inline_join_nests_under_each_relationship_the_linked_entity_its_holder_answered() -> Result<()> {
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
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&world.root)
        .join(InlineJoin::Inline)
        .join_level(1.try_into()?)
        .send()
        .await?;
    let root = retrieved.body();
    expect_that!(root, has_id(&world.root));
    for (number, target) in (1_u32..).zip(&world.targets) {
        let link = format!("link{number}");
        expect_that!(linked_entities(root, &[link.as_str()]), elements_are![has_id(target)]);
    }
    expect_that!(world.in_flight.peak(), eq(5));
    Ok(())
}
