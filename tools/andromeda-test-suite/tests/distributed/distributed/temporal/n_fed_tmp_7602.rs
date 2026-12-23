//! An aggregate counts the instances the same request lists, whatever the request leaves out.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    listed_and_counted::{listed_and_counted, queried_and_counted},
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
    shared_instance::HeldTemperatures,
};
use googletest::prelude::*;

/// Pins: broker A holds the temperature 1 of 20:00 of a Room under an `instanceId` broker B holds as 7, observed at 08:00
/// in the dataset a, a 5 of 10:00 and a 6 of 11:00 in a, and broker B a 9 of 12:00 and a humidity. Retrieve and Query
/// Temporal Evolution count as many temperatures as `aggregatedValues` as they list, without a parameter, with either
/// dataset, over the morning and the evening and with `lastN`, and Query does with a `q` on the temperature, with one that
/// the humidity meets as well, and under `splitEntities`. Without a parameter they list the 1, the 5, the 6 and the 9
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.5.3
/// Recorded: the aggregates and the instances are two representations of the Attribute instances of one merged Entity,
/// so the two are compared with each other where the clauses leave open which version a narrowed part joins with
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7602_an_aggregate_counts_the_instances_the_request_lists() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    HeldTemperatures::default()
        .shared(&namespace, 1, 20)?
        .at(5, 10)?
        .at(6, 11)?
        .within(&dataset)
        .hold(&broker, &room)
        .await?;
    HeldTemperatures::default()
        .shared(&namespace, 7, 8)?
        .within(&dataset)
        .at(9, 12)?
        .hold(&broker_b, &room)
        .await?;
    broker_b
        .temporal()
        .create_or_update(&room.evolution(&[Reading::new("humidity", 40, 9)])?)
        .send()
        .await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    expect_that!(listed_and_counted(&broker, &room, &WINDOW).await?, eq(&[1, 5, 6, 9]));

    let dataset = dataset.to_string();
    for narrowed in [
        [WINDOW.as_slice(), &[("datasetId", dataset.as_str())]].concat(),
        [WINDOW.as_slice(), &[("datasetId", "@none")]].concat(),
        vec![("timerel", "before"), ("timeAt", "2026-11-06T11:30:00Z")],
        vec![("timerel", "after"), ("timeAt", "2026-11-06T11:30:00Z")],
        [WINDOW.as_slice(), &[("lastN", "2"), ("datasetId", "@none")]].concat(),
    ] {
        expect_that!(listed_and_counted(&broker, &room, &narrowed).await?, len(gt(0)), "{narrowed:?}");
    }
    for filter in ["temperature>4", "temperature<4", "temperature==5|humidity==40", "temperature>4;temperature<8"] {
        for splitting in ["false", "true"] {
            let filtered = [WINDOW.as_slice(), &[("q", filter), ("splitEntities", splitting)]].concat();
            expect_that!(queried_and_counted(&broker, &room, &filtered).await?, len(gt(0)), "{filtered:?}");
        }
    }
    Ok(())
}
