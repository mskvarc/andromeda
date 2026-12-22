//! A split query aggregates the part of a source it does not tell the named Attributes.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    shared_averages::{AskedAverage, expect_average, mixing_units, rooms_at, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::query::EntitySplitting;

/// Pins: over a Room broker A holds with temperature 27 and broker B with temperature 21 and a load recorded in two unit
/// codes within the hour, Query Temporal Evolution of Entities as `aggregatedValues` avg with `splitEntities` true and
/// attrs=temperature answers a temperature average of 24 without a warning
/// Clause: 5.7.4.4, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7480_a_split_query_aggregates_the_part_of_a_source_it_does_not_tell_the_named_attributes() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    broker
        .temporal()
        .create_or_update(&temperature_at(&room_id, &room_type, 30, 27)?)
        .send()
        .await?
        .created()?;
    broker_b
        .temporal()
        .create_or_update(&mixing_units(&room_id, &room_type, 21)?)
        .send()
        .await?
        .created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let asked = AskedAverage {
        splitting: Some(EntitySplitting::Split),
        ..AskedAverage::naming(vec!["temperature".parse()?])
    };
    expect_average(&broker, (&room_id, &room_type), &asked, "temperature", 24).await?;
    Ok(())
}
