//! An entity capture keeps the createdAt and modifiedAt of what it retrieved, held here or at a source.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    snapshot_capture::await_status,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::SystemAttributes},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
    snapshot::{QueryDocument, SettledStatus, Snapshot, SnapshotId, SnapshotStatus},
};

/// Pins: broker A holds Room 1 and the temperature of Room 3, and the peer broker B Room 2 and the humidity of Room 3,
/// each Room modified after it was created. Query Entities with `sysAttrs` under a Snapshot of one entity query answers the
/// three as the live query does, the `createdAt` and `modifiedAt` of each Room and of each Attribute included
/// Clause: 5.16.1.4, 5.7.2.4, 4.8, 4.5.5
#[gtest]
#[tokio::test]
async fn n_snp_cre_9537_an_entity_capture_keeps_the_system_times_of_what_it_retrieved() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    for (holder, number, attribute) in [
        (&broker, 1, "temperature"),
        (&broker_b, 2, "temperature"),
        (&broker, 3, "temperature"),
        (&broker_b, 3, "humidity"),
    ] {
        let room = Room::of(&namespace, number)?;
        room.hold(holder, &[Reading::new(attribute, 20, 8)]).await?;
        let later = room.evolution(&[Reading::new(attribute, 21, 9)])?;
        holder.temporal().create_or_update(&later).send().await?;
    }
    let rooms = Room::of(&namespace, 1)?.entity_type;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(rooms.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let reader = broker.with_accept(Accept::any());
    let live = reader
        .entities()
        .query()
        .entity_type(&rooms)
        .system_attributes(SystemAttributes::Include)
        .send()
        .await?;
    expect_that!(live.items(), len(eq(3)));
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(QueryDocument::builder().entities([rooms.as_str()]).build()?)
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;
    await_status(&broker, &snapshot_id, SnapshotStatus::Settled(SettledStatus::Success)).await?;
    let captured = reader
        .on_snapshot(&snapshot_id)
        .entities()
        .query()
        .entity_type(&rooms)
        .system_attributes(SystemAttributes::Include)
        .send()
        .await?;
    expect_that!(captured.items(), eq(live.items()));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
