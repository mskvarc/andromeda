//! A Snapshot holds what each of its entity queries retrieved of one Entity, wherever its Attributes are held.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::capture_current,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::DatasetId,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
    snapshot::QueryDocument,
};

/// Pins: broker A holds Room 1, the peer broker B Room 2, and each of them a part of Room 3, every Room with a temperature
/// of two datasets and a humidity. A Snapshot with an entity query for the `attrs` temperature and one for the `attrs`
/// humidity, in either order and with a third for both, answers the three Rooms as the live query does, and one with a
/// query for each `datasetId` does too
/// Clause: 5.16.1.4, 5.7.2.4, 4.5.5
#[gtest]
#[tokio::test]
async fn n_snp_cre_9540_a_snapshot_holds_what_each_entity_query_retrieved_of_an_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let gauge = format!("urn:ngsi-ld:Dataset:{namespace}-gauge").parse::<DatasetId>()?;
    let temperatures = [Reading::new("temperature", 20, 8), Reading::new("temperature", 21, 9).within(&gauge)];
    let humidity = [Reading::new("humidity", 40, 10)];
    let whole = [temperatures.as_slice(), &humidity].concat();
    for (holder, number, readings) in [
        (&broker, 1, whole.as_slice()),
        (&broker_b, 2, &whole),
        (&broker, 3, &temperatures),
        (&broker_b, 3, &humidity),
    ] {
        Room::of(&namespace, number)?.hold(holder, readings).await?;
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
    let live = reader.entities().query().entity_type(&rooms).send().await?;
    expect_that!(live.items(), len(eq(3)));
    let listing = |attrs: &[&str]| -> Result<QueryDocument> { Ok(QueryDocument::builder().entities([rooms.as_str()]).attrs(attrs.iter().copied()).build()?) };
    let of_dataset = |dataset: DatasetId| -> Result<QueryDocument> { Ok(QueryDocument::builder().entities([rooms.as_str()]).dataset_ids([dataset]).build()?) };
    for (label, queries) in [
        ("the temperature first", vec![listing(&["temperature"])?, listing(&["humidity"])?]),
        ("the humidity first", vec![listing(&["humidity"])?, listing(&["temperature"])?]),
        (
            "both at last",
            vec![listing(&["temperature"])?, listing(&["humidity"])?, listing(&["temperature", "humidity"])?],
        ),
        ("by dataset", vec![of_dataset(DatasetId::DefaultInstance)?, of_dataset(gauge.clone())?]),
    ] {
        let snapshot_id = capture_current(&broker, &namespace, queries).await?;
        let captured = reader.on_snapshot(&snapshot_id).entities().query().entity_type(&rooms).send().await?;
        expect_that!(captured.items(), eq(live.items()), "{label}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
