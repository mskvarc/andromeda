//! A split query applies its attrs to the Room its parts make, whichever broker holds the named attribute.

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
use ngsi_ld::model::{EntityId, Input, Property, evolution::TemporalEntity};

/// Pins: over a Room whose temperature broker B holds and whose humidity 40 the broker holds, one with the two the other
/// way round, one with a humidity here and a name there, and one the broker alone holds whole, Query Temporal Evolution of
/// Entities with `splitEntities` true and attrs=temperature, normalized and as `aggregatedValues`, by GET and by POST,
/// answers and counts the first, the second and the fourth with temperature alone, and so it does under a q on the
/// humidity attrs leaves out
/// Clause: 5.7.4.3, 5.7.4.4, 4.5.5
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7502_a_split_query_applies_its_attrs_to_the_merged_parts() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_type = namespace.entity_type("Room")?;
    let there = namespace.urn("Room", 1)?;
    let here = namespace.urn("Room", 2)?;
    let nowhere = namespace.urn("Room", 3)?;
    let whole = namespace.urn("Room", 4)?;
    let humid = |id: &EntityId| -> Result<TemporalEntity<Input>> {
        Ok(TemporalEntity::builder()
            .id(id.clone())
            .entity_type(room_type.clone())
            .property("humidity", Property::builder(40).observed_at("2026-11-06T08:00:00Z".parse()?))
            .build()?)
    };
    let named = TemporalEntity::builder()
        .id(nowhere.clone())
        .entity_type(room_type.clone())
        .property("name", Property::builder("Lab").observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    for evolution in [
        humid(&there)?,
        temperature_at(&here, &room_type, 0, 27)?,
        humid(&nowhere)?,
        room(&whole, &room_type, 21, 40)?,
    ] {
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    for evolution in [temperature_at(&there, &room_type, 0, 27)?, humid(&here)?, named] {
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
    let warmed = [(&there, &["temperature"][..]), (&here, &["temperature"][..]), (&whole, &["temperature"][..])];
    expect_selected(&broker, &room_type, &["temperature"], None, &warmed).await?;
    expect_selected(&broker, &room_type, &["temperature"], Some(30), &warmed).await
}
