//! A type two registrations of one source answer is named once.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    shared_ponds::{depth_at, expect_aggregated_types, expect_normalized_types, ponds_at},
};
use googletest::prelude::*;
use ngsi_ld::query::type_selection;

/// Pins: over a Pond broker B alone holds and two registrations of broker B match, Retrieve and Query Temporal Evolution of
/// Entities as `aggregatedValues` answer its one type as a string, and so do they normalized
/// Clause: 4.5.1, 5.7.3.4, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7485_a_type_two_registrations_of_one_source_answer_is_named_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let pond_id = namespace.urn("Pond", 1)?;
    let pond_type = namespace.entity_type("Pond")?;
    broker_b
        .temporal()
        .create_or_update(&depth_at(&pond_id, &[&pond_type], 0, 3)?)
        .send()
        .await?
        .created()?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .registration(&namespace.registration_id(2)?);
    for number in [1, 2] {
        broker
            .registrations()
            .register(&ponds_at(&namespace, number, &pond_type, broker::peer(PeerRole::B)?)?)
            .send()
            .await?;
    }
    let ponds = type_selection::entity_type(&pond_type).build()?;
    expect_aggregated_types(&broker, &pond_id, &ponds, &[&pond_type]).await?;
    expect_normalized_types(&broker, &pond_id, &ponds, &[&pond_type]).await
}
