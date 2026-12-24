//! A Snapshot of an entity query and a temporal query of one Entity answers the Entity as the entity query retrieved it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::values,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    snapshot_capture::await_status,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeName, EntityFragment},
    query::temporal_query::TemporalQuery,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
    snapshot::{QueryDocument, SettledStatus, Snapshot, SnapshotId, SnapshotStatus},
};

/// Pins: broker A holds Room 1 and the peer broker B Room 2, each with a temperature of 1 observed at 08:00, a humidity of 7
/// and a pressure of 9. The temperature is then replaced by a 5 without `observedAt`, and the humidity deleted. A Snapshot
/// with an entity query and a temporal query for both Rooms answers them as Query Entities does without it: the
/// temperature is 5, and there is no humidity. The temporal query answers the temperature of 1 under it
/// Clause: 5.16.1.4, 5.7.2.4, 5.7.4.4
/// Recorded: "The retrieved Entity information shall be stored", and the history a temporal query retrieved is no newer
/// state of the Entity than the one the entity query did
#[gtest]
#[tokio::test]
async fn n_snp_cre_9561_the_history_of_an_entity_changes_nothing_of_the_state_retrieved_beside_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let humidity: AttributeName = "humidity".parse()?;
    for (holder, number) in [(&broker, 1), (&broker_b, 2)] {
        let room = Room::of(&namespace, number)?;
        let readings = [
            Reading::new("temperature", 1, 8),
            Reading::new("humidity", 7, 8),
            Reading::new("pressure", 9, 8),
        ];
        room.hold(holder, &readings).await?;
        let replaced = EntityFragment::builder().property("temperature", 5).build()?;
        holder.entities().append_attributes(&room.id, &replaced).send().await?.done()?;
        holder.entities().delete_attribute(&room.id, &humidity).send().await?;
    }
    let rooms = Room::of(&namespace, 1)?.entity_type;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(rooms.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .operations([DistributedOperation::QueryEntity, DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(QueryDocument::builder().entities([rooms.as_str()]).build()?)
        .temporal_query(QueryDocument::temporal_builder(window.clone()).entities([rooms.as_str()]).build()?)
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;
    await_status(&broker, &snapshot_id, SnapshotStatus::Settled(SettledStatus::Success)).await?;

    let reader = broker.with_accept(Accept::any());
    let live = reader.entities().query().entity_type(&rooms).send().await?;
    expect_that!(live.items(), len(eq(2)));
    let captured = reader.on_snapshot(&snapshot_id);
    let held = captured.entities().query().entity_type(&rooms).send().await?;
    expect_that!(held.items(), eq(live.items()));
    let earlier = [1, 2]
        .into_iter()
        .map(|number| Ok((Room::of(&namespace, number)?.id, vec![1])))
        .collect::<Result<Vec<_>>>()?;
    expect_that!(values(captured.temporal(), &rooms, "temperature", window).await?, eq(&earlier));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
