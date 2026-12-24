//! A capture reads a source that disregards the datasets of its query whole, up to the instances one query gathers.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::values,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    snapshot_capture::{SnapshotQuery, await_query_problem, await_query_result},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method};
use ngsi_ld::{
    http::headers::Accept,
    model::{DatasetId, ErrorType},
    query::temporal_query::TemporalQuery,
    snapshot::{ExecutionStatus, QueryDocument, SettledStatus, Snapshot, SnapshotId},
};

/// Pins: a source answers a temporal query for the dataset a in two parts of two temperatures each, all of that dataset.
/// broker-f gathers at most 3 attribute instances of its sources for one query, and asks the source once for the
/// instances of a dataset nobody has. Where the source answers none, a Snapshot of the query holds the four temperatures.
/// Where it answers one, the Snapshot ends failure with a 403 `TooManyResults` problem whose detail names
/// `federation.query.max_instances`
/// Clause: 4.12, 5.5.6, 5.7.4.4, 5.16.1.4, 5.2.42, 6.3.10
/// Recorded: the version of an instance in another dataset replaces the one in the dataset a, on whichever page it comes.
/// Only a source that disregards `datasetId` answers one, so Andromeda reads such a source whole before it stores
/// anything, up to the limit clause 5.5.6 leaves to the implementation, and every other source page after page
#[gtest]
#[tokio::test]
async fn o_snp_cre_9546_a_capture_reads_a_source_that_disregards_datasets_whole_up_to_the_instance_limit() -> Result<()> {
    let bounded = broker::client(BrokerRole::F)?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    for disregards in [false, true] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        let dataset = namespace.urn_text("Dataset", "a").parse::<DatasetId>()?;
        let readings = |hours: [u32; 2]| hours.map(|hour| Reading::new("temperature", i64::from(hour), hour).within(&dataset));
        let (first, rest) = (room.evolution(&readings([8, 9]))?, room.evolution(&readings([10, 11]))?);
        let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
        let source = ContextSource::start().await?;
        let asked = |priority| SourceRequest::new(Method::GET, path).priority(priority);
        let unheld = SourceRequest::new(Method::GET, path).query("datasetId", &snapshot_id);
        let shown = if disregards { vec![rest.clone()] } else { Vec::new() };
        for (request, answer) in [
            (asked(1).query("offset", 2), source_answer::temporal_entities(&[])),
            (unheld.clone().priority(2), source_answer::temporal_entities(&shown)),
            (
                asked(3).query_containing("timeAt", "2026-11-06T09:30"),
                source_answer::temporal_entities(&[rest]),
            ),
            (
                asked(4),
                source_answer::partial_temporal_entities(&[first], HeaderValue::from_static("DateTime 2026-11-06T00:00:00Z-2026-11-06T09:30:00Z/*")),
            ),
        ] {
            source.answer_when(request, answer).await?;
        }
        bounded
            .registrations()
            .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&bounded).registration(&namespace.registration_id(1)?);
        let snapshot = Snapshot::builder()
            .id(snapshot_id.clone())
            .temporal_query(
                QueryDocument::temporal_builder(window.clone())
                    .entities([room.entity_type.as_str()])
                    .dataset_ids([dataset.clone()])
                    .build()?,
            )
            .build()?;
        bounded.snapshots().create(&snapshot).send().await?;
        if disregards {
            let problem = await_query_problem(&bounded, &snapshot_id, SettledStatus::Failure, SnapshotQuery::Temporal(0)).await?;
            expect_that!(problem.error_type, some(eq(&ErrorType::TooManyResults)));
            expect_that!(problem.status, some(eq(403)));
            expect_that!(problem.detail, some(contains_substring("federation.query.max_instances")));
        } else {
            let detail = await_query_result(&bounded, &snapshot_id, SettledStatus::Success, SnapshotQuery::Temporal(0)).await?;
            expect_that!(detail.result_status, eq(ExecutionStatus::Success));
            expect_that!(detail.problem_details, none());
            let reader = bounded.with_accept(Accept::any());
            let captured = values(reader.on_snapshot(&snapshot_id).temporal(), &room.entity_type, "temperature", window.clone()).await?;
            expect_that!(captured, eq(&[(room.id.clone(), vec![8, 9, 10, 11])]));
        }
        expect_that!(source.received_matching(&unheld).await?, len(eq(1)), "disregards: {disregards}");
        bounded.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
