//! A capture of a temporal query names a source that failed for a linked Entity its q reads.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    snapshot_capture::{SnapshotQuery, await_query_result},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::{Property, Relationship, VocabTerm, evolution::TemporalEntity},
    query::{EntitySplitting, Join, q::Query, temporal_query::TemporalQuery},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
    snapshot::{ExecutionStatus, QueryDocument, SettledStatus, Snapshot, SnapshotId},
};

/// Pins: over a Vehicle held here with a speed of 60 and in a further part by a source, in a Parking whose source answers
/// 500, a Snapshot of the temporal query for a speed above 50 or a Parking with more than 3 free places, with
/// `splitEntities` true, ends in success, and its execution details carry a `BadGateway` problem whose detail names the
/// Parking once
/// Clause: 5.16.1.4, 5.7.4.4, 5.2.42, 6.3.17
/// Recorded: Andromeda extension, not v1.9.1: clause 5.7.4.4 raises `BadRequestData` when filter conditions indicate the
/// use of Linked Entity retrieval; the `temporal_linked_retrieval` extension, on broker E alone, admits the hop
#[gtest]
#[tokio::test]
async fn a_snp_cre_9924_a_source_that_failed_for_a_hop_of_a_temporal_query_is_named() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::E)?;
    let source = ContextSource::start().await?;
    let (vehicle_type, parking_type) = (namespace.entity_type("Vehicle")?, namespace.entity_type("Parking")?);
    let (vehicle_id, parking_id) = (namespace.urn("Vehicle", 1)?, namespace.urn("Parking", 1)?);
    let observed = "2026-11-06T08:00:00Z";
    let vehicle = || TemporalEntity::builder().id(vehicle_id.clone()).entity_type(vehicle_type.clone());
    let parked = Relationship::builder(parking_id.clone())
        .object_type(VocabTerm::from(&parking_type))
        .observed_at(observed.parse()?);
    let here = vehicle()
        .property("speed", Property::builder(60).observed_at(observed.parse()?))
        .relationship("parkedAt", parked)
        .build()?;
    broker.temporal().create_or_update(&here).send().await?;
    let there = vehicle().property("colour", Property::builder("red").observed_at(observed.parse()?)).build()?;
    let vehicles = |priority| SourceRequest::new(Method::GET, "/vehicles/ngsi-ld/v1/temporal/entities").priority(priority);
    source
        .answer_when(vehicles(1).without_query("offset"), source_answer::temporal_entities(&[there]))
        .await?;
    source.answer_when(vehicles(2), source_answer::temporal_entities(&[])).await?;
    source
        .answer_when(
            SourceRequest::matching(Method::GET, "/parkings/.*"),
            source_answer::status(StatusCode::INTERNAL_SERVER_ERROR),
        )
        .await?;
    let mut cleanups = Vec::new();
    for (n, prefix, kind, entity_type) in [(1, "vehicles", "Vehicle", &vehicle_type), (2, "parkings", "Parking", &parking_type)] {
        let registration_id = namespace.registration_id(n)?;
        let registration = CSourceRegistration::builder(source.endpoint(prefix)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(entity_type.clone()).with_id_pattern(namespace.id_pattern(kind)?)])
                .build()?])
            .operations([DistributedOperation::QueryTemporal, DistributedOperation::RetrieveTemporal])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        cleanups.push(Cleanup::of(&broker).registration(&registration_id));
    }

    let query = QueryDocument::temporal_builder(TemporalQuery::after("2026-11-06T00:00:00Z".parse()?))
        .entities([vehicle_type.as_str()])
        .q("speed>50|parkedAt{free}>3".parse::<Query>()?)
        .join(Join::Inline)
        .join_level(1)
        .split_entities(EntitySplitting::Split)
        .build()?;
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder().id(snapshot_id.clone()).temporal_query(query).build()?;
    broker.snapshots().create(&snapshot).send().await?;
    let detail = await_query_result(&broker, &snapshot_id, SettledStatus::Success, SnapshotQuery::Temporal(0)).await?;
    expect_that!(detail.result_status, eq(ExecutionStatus::Success));
    let problem = detail.problem_details.or_fail()?;
    expect_that!(
        problem.error_type.as_ref().map(ToString::to_string),
        some(eq("https://uri.etsi.org/ngsi-ld/errors/BadGateway"))
    );
    let text = problem.detail.or_fail()?;
    expect_that!(text.matches(&format!("linked entity {parking_id}")).count(), eq(1), "{text}");
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
