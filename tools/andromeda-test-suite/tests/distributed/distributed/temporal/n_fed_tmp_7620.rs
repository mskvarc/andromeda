//! Naming the one dataset there is changes nothing in the answer to a filtered query.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    listed_and_counted::queried_and_counted,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
    shared_instance::HeldTemperatures,
};
use googletest::prelude::*;

/// Pins: broker B holds a temperature 9 of a Room observed at 08:00 and broker A the same instance, by its `instanceId`, as
/// 1 observed at 10:00, beside a 7 it alone has, none of them with a `datasetId`. Query Temporal Evolution with
/// `q=temperature>5` lists the same temperatures with `datasetId=@none` as without, the 7 among them and the 1 not, and
/// counts and compares the same ones as `aggregatedValues`
/// Clause: 5.7.4.4, 4.5.5.3
/// Recorded: step S8 removes "all Attribute instances whose datasetId is not specified", and no instance here has another
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7620_naming_the_only_dataset_changes_no_filtered_answer() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    HeldTemperatures::default()
        .shared(&namespace, 9, 8)?
        .hold(&broker::client(BrokerRole::B)?, &room)
        .await?;
    HeldTemperatures::default().shared(&namespace, 1, 10)?.at(7, 11)?.hold(&broker, &room).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

    let filtered = [WINDOW.as_slice(), &[("q", "temperature>5")]].concat();
    let of_every_dataset = queried_and_counted(&broker, &room, &filtered).await?;
    expect_that!(of_every_dataset, all!(contains(eq(&7)), not(contains(eq(&1)))));
    let named = [filtered.as_slice(), &[("datasetId", "@none")]].concat();
    expect_that!(queried_and_counted(&broker, &room, &named).await?, eq(&of_every_dataset));
    Ok(())
}
