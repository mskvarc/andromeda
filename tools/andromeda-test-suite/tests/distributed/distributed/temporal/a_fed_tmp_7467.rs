//! The temporal Linked Entities five holders answer at once read in the order the root names them.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    identity_matcher::has_id,
    linked_holders::{Holder, LinkedApi, LinkedHolders},
    linked_temporal_fixtures::send_joined,
    namespace::Namespace,
    temporal_page_body::entities,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::{NormalizedTemporal, QueryTemporalEvolution},
    query::{Join, builders::SelectorTypeBuilder, temporal_query},
};

/// Pins: under `temporal_linked_retrieval` a flat Query Temporal Evolution with `joinLevel` 1 on broker E of a root
/// whose history names with `objectType` five Buildings whose histories brokers A, B, C, D and F hold, each reached
/// through a relay that holds a request until the relays hold five and then 1 s for the first named and 200 ms less
/// for every next one, answers the root and then the five Buildings in the order the root names them, and the relays
/// held the five requests at once
/// Clause: 4.5.23, 4.5.23.1, 5.7.4
/// Recorded: Andromeda extension, not v1.9.1: clauses 5.7.3.4 and 5.7.4.4 admit no Linked Entity retrieval on the
/// temporal operations; the `temporal_linked_retrieval` extension, on broker E alone, admits it under the Core rules
/// of clause 4.5.23 over the window of the request, asking the holders of one level at once, at most
/// `federation.forwarding.max_concurrent` of them, and keeping their answers in the order the root names them
#[gtest]
#[tokio::test]
async fn a_fed_tmp_7467_the_temporal_linked_entities_five_holders_answer_at_once_read_in_the_order_the_root_names_them() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker_e = broker::client(BrokerRole::E)?;
    let world = LinkedHolders::hold(
        &broker_e,
        &namespace,
        LinkedApi::Temporal,
        5,
        [
            Holder::after(BrokerRole::Front, 1_000),
            Holder::after(BrokerRole::B, 800),
            Holder::after(BrokerRole::C, 600),
            Holder::after(BrokerRole::D, 400),
            Holder::after(BrokerRole::F, 200),
        ],
    )
    .await?;
    let window = temporal_query::between("2020-08-01T12:00:00Z".parse()?, "2020-08-01T12:10:00Z".parse()?).build()?;
    let selector = SelectorTypeBuilder::from(&world.building_type).build()?;
    let ids = [world.root.clone()];
    let query = QueryTemporalEvolution::builder()
        .temporal_q(&window)
        .entity_type(&selector)
        .ids(&ids)
        .format(NormalizedTemporal)
        .build();
    // The temporal query writes no `join`, so the parameters follow the query it writes.
    let answer = send_joined(&broker_e, &query, Join::Flat, 1).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    expect_that!(
        entities(&answer)?,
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
