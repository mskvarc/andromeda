//! A split query selects the Rooms of a source by its attrs and answers the named attributes alone.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::room,
    shared_averages::{rooms_at, temperature_at},
    split_attribute_lists::expect_selected,
};
use googletest::prelude::*;

/// Pins: over two Rooms broker B alone holds, one with a temperature, a humidity and a name and one with a temperature
/// alone, Query Temporal Evolution of Entities with `splitEntities` true, normalized and as `aggregatedValues`, by GET and
/// by POST, answers and counts under attrs=humidity the first Room with humidity alone, with and without a q on it, under
/// attrs=name,temperature both Rooms with what they hold of the two, and under attrs=pressure no Room
/// Clause: 5.7.4.3, 5.7.4.4, 6.3.13
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7501_a_split_query_selects_and_reduces_what_a_source_answered_by_its_attrs() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_type = namespace.entity_type("Room")?;
    let (whole, bare) = (namespace.urn("Room", 1)?, namespace.urn("Room", 2)?);
    for evolution in [room(&whole, &room_type, 21, 40)?, temperature_at(&bare, &room_type, 0, 27)?] {
        broker_b.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    expect_selected(&broker, &room_type, &["humidity"], None, &[(&whole, &["humidity"])]).await?;
    expect_selected(&broker, &room_type, &["humidity"], Some(30), &[(&whole, &["humidity"])]).await?;
    expect_selected(
        &broker,
        &room_type,
        &["name", "temperature"],
        None,
        &[(&whole, &["name", "temperature"]), (&bare, &["temperature"])],
    )
    .await?;
    expect_selected(&broker, &room_type, &["pressure"], None, &[]).await
}
