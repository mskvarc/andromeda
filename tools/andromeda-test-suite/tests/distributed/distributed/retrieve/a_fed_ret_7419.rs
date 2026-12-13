//! A holder answering past its timeout fails its own Linked Entity alone.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    eventually::retried,
    identity_matcher::has_id,
    linked_holders::{Holder, LinkedApi, LinkedHolders},
    namespace::Namespace,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::{Accept, NgsiLdWarning, NgsiLdWarnings},
    model::NgsiLdMediaType,
};

/// Pins: a flat Retrieve Entity with `joinLevel` 1 on broker A of a root naming with `objectType` five Buildings held
/// by brokers B to F, each reached through a relay that holds a request until the relays hold five and then 6 s for
/// the first, whose registration's `management.timeout` is 2000 ms, and 1 s for the others, answers the root and the
/// other four Buildings in the order the root names them, with a warning naming the first, whose registration alone
/// counts a failure, and the relays held the five requests at once
/// Clause: 4.5.23, 4.5.23.1, 5.2.34, 6.3.17, Table 5.2.9-2
/// Recorded: Andromeda choice, not v1.9.1: the holders of one level are asked at once, so a holder answering slowly
/// holds back no other Linked Entity of the level
#[gtest]
#[tokio::test]
async fn a_fed_ret_7419_a_holder_answering_past_its_timeout_fails_its_own_linked_entity_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let world = LinkedHolders::hold(
        &broker,
        &namespace,
        LinkedApi::Core,
        5,
        [
            Holder::after(BrokerRole::B, 6_000).timing_out_after(2_000),
            Holder::after(BrokerRole::C, 1_000),
            Holder::after(BrokerRole::D, 1_000),
            Holder::after(BrokerRole::E, 1_000),
            Holder::after(BrokerRole::F, 1_000),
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
            has_id(&world.targets[1]),
            has_id(&world.targets[2]),
            has_id(&world.targets[3]),
            has_id(&world.targets[4])
        ]
    );
    let warnings = retrieved.warnings().valid().map_or_default(NgsiLdWarnings::as_slice);
    expect_that!(
        warnings.iter().map(NgsiLdWarning::text).collect::<Vec<_>>(),
        contains(contains_substring(world.targets[0].to_string()))
    );
    expect_that!(world.in_flight.peak(), eq(5));
    retried(async || {
        for (position, registration_id) in world.registrations.iter().enumerate() {
            let registration = broker
                .with_accept(Accept::new(NgsiLdMediaType::Json))
                .registrations()
                .retrieve(registration_id)
                .send()
                .await?;
            match position {
                0 => verify_that!(registration.output().times_failed, some(eq(1)))?,
                _ => verify_that!(registration.output().times_failed, none())?,
            }
        }
        Ok(())
    })
    .await?;
    Ok(())
}
