//! A split temporal capture reads a source's instances of every dataset and stores those of the named one.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    evolution_matcher::{has_evolution, lacks_evolution},
    identity_matcher::has_id,
    namespace::Namespace,
    nth::nth,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    snapshot_capture::await_status,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    query::{
        EntitySplitting,
        q,
        temporal_query::{self, TemporalQuery},
    },
    snapshot::{QueryDocument, SettledStatus, Snapshot, SnapshotId, SnapshotStatus},
};

/// Pins: a Snapshot whose one temporal query by type has `splitEntities` true, attrs temperature, the `datasetId` a and
/// q=humidity==40 captures the Room whose temperatures of 20 by default and 21 in a and humidity of 40 broker B holds, with
/// the 21 alone
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.5
#[gtest]
#[tokio::test]
async fn n_snp_cre_9506_a_split_temporal_capture_reads_every_dataset_of_a_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let room = Room::of(&namespace, 1)?;
    let readings = [
        Reading::new("temperature", 20, 8),
        Reading::new("temperature", 21, 9).within(&dataset),
        Reading::new("humidity", 40, 8),
    ];
    room.hold(&broker_b, &readings).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .temporal_query(
            QueryDocument::temporal_builder(TemporalQuery::after("2026-11-06T00:00:00Z".parse()?))
                .entities([room.entity_type.as_str()])
                .attrs(["temperature"])
                .dataset_ids([dataset.clone()])
                .q(q::attr("humidity").eq(40))
                .split_entities(EntitySplitting::Split)
                .build()?,
        )
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;
    await_status(&broker, &snapshot_id, SnapshotStatus::Settled(SettledStatus::Success)).await?;
    let page = broker
        .with_accept(Accept::any())
        .on_snapshot(&snapshot_id)
        .temporal()
        .query(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
        .entity_type(&room.entity_type)
        .send()
        .await?;
    expect_that!(page.items(), elements_are![has_id(&room.id)]);
    expect_that!(
        page.items(),
        nth(
            0,
            all!(
                lacks_evolution("humidity"),
                has_evolution(
                    "temperature",
                    all!(len(eq(1)), nth(0, any_attribute().value(21).with_dataset_id(dataset.clone())))
                )
            )
        )
    );
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
