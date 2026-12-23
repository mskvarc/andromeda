//! A Snapshot holds an Entity of a Context Source whose listed Attribute is in another dataset than the named one.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::lacks_attribute,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
    snapshot_capture::await_status,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, Property},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    snapshot::{QueryDocument, SettledStatus, Snapshot, SnapshotId, SnapshotStatus},
};

/// Pins: A Snapshot of the Rooms with attrs level and the `datasetId` a, over Room 1, which the broker holds, and Room 2,
/// which broker B holds, each with a level in the dataset b, holds both without a level, as Query Entities answers them
/// Clause: 5.16.1.4, 5.7.2.4, 4.5.5.1
#[gtest]
#[tokio::test]
async fn n_snp_cre_9862_a_snapshot_holds_an_entity_of_another_dataset_whichever_broker_holds_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_type = namespace.entity_type("Room")?;
    let rooms = [namespace.urn("Room", 1)?, namespace.urn("Room", 2)?];
    for (id, holder) in [(&rooms[0], &broker), (&rooms[1], &broker_b)] {
        let room = Entity::builder()
            .id(id.clone())
            .entity_type(room_type.clone())
            .property("level", Property::builder(2).dataset_id(namespace.dataset_id("Dataset", "b")?))
            .build()?;
        holder.entities().create(&room).send().await?.done()?;
    }
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(
            QueryDocument::builder()
                .entities([room_type.as_str()])
                .attrs(["level"])
                .dataset_ids([namespace.dataset_id("Dataset", "a")?])
                .build()?,
        )
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;
    await_status(&broker, &snapshot_id, SnapshotStatus::Settled(SettledStatus::Success)).await?;
    let page = broker
        .with_accept(Accept::any())
        .on_snapshot(&snapshot_id)
        .entities()
        .query()
        .entity_type(&room_type)
        .send()
        .await?;
    expect_that!(
        page.items(),
        unordered_elements_are![
            all!(has_id(&rooms[0]), lacks_attribute("level")),
            all!(has_id(&rooms[1]), lacks_attribute("level"))
        ]
    );
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
