//! An entity two sources type differently has the types of both.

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

/// Pins: over a Pond broker B holds as a Pond and broker C as a Basin, Retrieve and Query Temporal Evolution of Entities
/// answer both types, each once, as `aggregatedValues` and normalized
/// Clause: 4.16, 4.5.1, 5.7.3.4, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7486_an_entity_two_sources_type_differently_has_the_types_of_both() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let pond_id = namespace.urn("Pond", 1)?;
    let pond_type = namespace.entity_type("Pond")?;
    let basin_type = namespace.entity_type("Basin")?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .registration(&namespace.registration_id(2)?);
    for (number, role, peer, entity_type, minute) in [(1, BrokerRole::B, PeerRole::B, &pond_type, 0), (2, BrokerRole::C, PeerRole::C, &basin_type, 30)] {
        broker::client(role)?
            .temporal()
            .create_or_update(&depth_at(&pond_id, &[entity_type], minute, 3)?)
            .send()
            .await?
            .created()?;
        broker
            .registrations()
            .register(&ponds_at(&namespace, number, entity_type, broker::peer(peer)?)?)
            .send()
            .await?;
    }
    let either = type_selection::entity_type(&pond_type).or(&basin_type).build()?;
    expect_aggregated_types(&broker, &pond_id, &either, &[&pond_type, &basin_type]).await?;
    expect_normalized_types(&broker, &pond_id, &either, &[&pond_type, &basin_type]).await
}
