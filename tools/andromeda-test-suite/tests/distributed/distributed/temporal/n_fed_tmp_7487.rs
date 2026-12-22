//! An entity held here gains the types a source gives it.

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

/// Pins: over a Pond this broker holds as a Pond and a Lake and broker B as a Pond and a Basin, Retrieve and Query Temporal
/// Evolution of Entities answer the three types, each once, as `aggregatedValues` and normalized
/// Clause: 4.16, 4.5.1, 5.7.3.4, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7487_an_entity_held_here_gains_the_types_a_source_gives_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let pond_id = namespace.urn("Pond", 1)?;
    let pond_type = namespace.entity_type("Pond")?;
    let lake_type = namespace.entity_type("Lake")?;
    let basin_type = namespace.entity_type("Basin")?;
    broker
        .temporal()
        .create_or_update(&depth_at(&pond_id, &[&pond_type, &lake_type], 30, 5)?)
        .send()
        .await?
        .created()?;
    broker_b
        .temporal()
        .create_or_update(&depth_at(&pond_id, &[&pond_type, &basin_type], 0, 3)?)
        .send()
        .await?
        .created()?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    broker
        .registrations()
        .register(&ponds_at(&namespace, 1, &pond_type, broker::peer(PeerRole::B)?)?)
        .send()
        .await?;
    let ponds = type_selection::entity_type(&pond_type).build()?;
    let types = [&pond_type, &lake_type, &basin_type];
    expect_aggregated_types(&broker, &pond_id, &ponds, &types).await?;
    expect_normalized_types(&broker, &pond_id, &ponds, &types).await
}
