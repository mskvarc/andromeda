//! A read of one dataset leaves out an instance this broker has moved to another.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    listed_and_counted::{listed_and_counted, queried_and_counted},
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
    shared_instance::HeldTemperatures,
};
use googletest::prelude::*;
use ngsi_ld::{http::headers::Accept, model::DatasetId, query::temporal_query::TemporalQuery, snapshot::QueryDocument};

/// Pins: broker B holds a temperature 1 of a Room in the dataset 1, observed at 08:00, and broker A the same instance, by
/// its `instanceId`, as 2 in the dataset 2, observed at 20:00, beside a 7 of the dataset 1 that it alone has. Retrieve and
/// Query Temporal Evolution, with `splitEntities` and without, list the 7 alone with the `datasetId` of the dataset 1 and
/// the 2 alone with that of the dataset 2, and count and compare the same ones as `aggregatedValues`. Without a `datasetId`
/// they list both. Of a second Room, where broker A has the later version and nothing else, they answer no temperature
/// under the dataset 1. A Snapshot of the query for the dataset 1 holds the 7 alone of the two Rooms
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.5.3, 5.16.1.4
/// Recorded: the clauses merge what the Context Sources answer first and keep "only the Attribute instances whose datasetId
/// is specified" of the merged Entity, in which the later version of the instance is of the dataset 2
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7558_a_dataset_holds_no_instance_this_broker_moved_to_another() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let datasets: Vec<DatasetId> = [1, 2]
        .into_iter()
        .map(|number| Ok(namespace.urn_text("Dataset", number).parse()?))
        .collect::<Result<_>>()?;
    HeldTemperatures::default()
        .shared(&namespace, 1, 8)?
        .within(&datasets[0])
        .hold(&broker_b, &room)
        .await?;
    HeldTemperatures::default()
        .shared(&namespace, 2, 20)?
        .within(&datasets[1])
        .at(7, 12)?
        .within(&datasets[0])
        .hold(&broker, &room)
        .await?;
    let moved = Room::of(&namespace, 2)?;
    for (holder, dataset, value, hour) in [(&broker_b, &datasets[0], 1, 8), (&broker, &datasets[1], 2, 20)] {
        HeldTemperatures::default()
            .shared(&namespace, value, hour)?
            .within(dataset)
            .hold(holder, &moved)
            .await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

    let [first, second] = [datasets[0].to_string(), datasets[1].to_string()];
    for (named, listed) in [
        (&[("datasetId", first.as_str())][..], &[7][..]),
        (&[("datasetId", second.as_str())], &[2]),
        (&[], &[2, 7]),
    ] {
        let parameters = [WINDOW.as_slice(), named].concat();
        expect_that!(listed_and_counted(&broker, &room, &parameters).await?, eq(listed), "{named:?}");
        let split = [parameters.as_slice(), &[("splitEntities", "true")]].concat();
        expect_that!(queried_and_counted(&broker, &room, &split).await?, eq(listed), "{named:?}");
    }

    let emptied = [WINDOW.as_slice(), &[("datasetId", first.as_str())]].concat();
    expect_that!(listed_and_counted(&broker, &moved, &emptied).await?, is_empty());

    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let of_the_first = QueryDocument::temporal_builder(window.clone())
        .entities([room.entity_type.as_str()])
        .dataset_ids([datasets[0].clone()])
        .build()?;
    let snapshot_id = capture(&broker, &namespace, [of_the_first]).await?;
    let reader = broker.with_accept(Accept::any());
    let stored = values(reader.on_snapshot(&snapshot_id).temporal(), &room.entity_type, "temperature", window).await?;
    let with_a_temperature: Vec<_> = stored.into_iter().filter(|(_, temperatures)| !temperatures.is_empty()).collect();
    expect_that!(with_a_temperature, eq(&vec![(room.id.clone(), vec![7])]));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
