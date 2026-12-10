//! A capture whose local and peer entities together pass the entity limit records too many results.

use andromeda_test_suite::{
    bounded_federation::{hold_vehicles, register_peer},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    snapshot_capture::{SnapshotQuery, await_query_problem},
};
use googletest::prelude::*;
use ngsi_ld::{
    model::ErrorType,
    registration::RegistrationMode,
    snapshot::{QueryDocument, SettledStatus, Snapshot, SnapshotId},
};

/// Pins: A Snapshot on broker-f, whose limit is 5 distinct entities, over a type broker-f holds Entities 1 to 3 of
/// and peer broker B, under an inclusive registration, holds Entities 4 to 6 of, 3 Entities each and 6 merged, ends
/// failure, and its query's execution details are failure with a 403 `TooManyResults` problem whose detail names
/// `federation.query.max_entities`
/// Clause: 4.12, 5.5.6, 5.7.2.4, 5.16.1.4, 5.2.42
/// Recorded: clause 5.5.6 leaves the threshold of `TooManyResults` to the implementation; broker-f gathers at most 5
/// distinct entities and 15 source rows; clause 5.16.1.4 executes a Snapshot query following clause 5.7.2.4, so the
/// capture is refused as Query Entities over the same merged collection is
#[gtest]
#[tokio::test]
async fn o_snp_cre_8165_a_capture_whose_local_and_peer_entities_together_pass_the_entity_limit_records_too_many_results() -> Result<()> {
    let namespace = Namespace::fresh();
    let bounded = broker::client(BrokerRole::F)?;
    let broker_b = broker::client(BrokerRole::B)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    hold_vehicles(&bounded, &namespace, &[1, 2, 3]).await?;
    hold_vehicles(&broker_b, &namespace, &[4, 5, 6]).await?;
    let registration_id = register_peer(&bounded, &namespace, 1, PeerRole::B, RegistrationMode::Inclusive).await?;
    let _registration_cleanup = Cleanup::of(&bounded).registration(&registration_id);
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(QueryDocument::builder().entities([vehicle_type.as_str()]).build()?)
        .build()?;
    bounded.snapshots().create(&snapshot).send().await?;
    let problem = await_query_problem(&bounded, &snapshot_id, SettledStatus::Failure, SnapshotQuery::Entity(0)).await?;
    expect_that!(problem.error_type, some(eq(&ErrorType::TooManyResults)));
    expect_that!(problem.status, some(eq(403)));
    expect_that!(problem.detail, some(contains_substring("federation.query.max_entities")));
    bounded.snapshots().delete(&snapshot_id).send().await?;
    bounded.registrations().delete(&registration_id).send().await?;
    Ok(())
}
