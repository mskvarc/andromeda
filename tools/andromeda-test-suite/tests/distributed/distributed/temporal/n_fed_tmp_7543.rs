//! The 501 of the one source holding all of the data stands where it refuses its instances too.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room, WINDOW},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode};
use std::slice;

/// The path the source answers a query at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over a redirect registration of a source that answers `aggregatedValues` with 501, Query and Retrieve Temporal
/// Evolution of a Room as `aggregatedValues` `totalCount` answer 200 with the 2 temperatures the source answers in the
/// normalized representation. They answer 501 when the source answers that with 501 as well, or with 503
/// Clause: 6.3.7, 6.3.17, Table 6.4.3.2-3, 5.7.3.4, 5.7.4.4
/// Recorded: the 501 "is used by Registered Context Sources to indicate that the data format of the request is
/// unsupported", and the normalized representation is one each supports "at a minimum", so the 501 to another
/// representation is the outcome of the request only where the instances can't be had
/// Tenant: private (a retrieval names no type, so a registration of another test without an id pattern matches it too,
/// and its source is then not the only one)
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7543_a_declined_aggregate_stands_where_the_instances_are_refused_too() -> Result<()> {
    let broker = broker::private_tenant(&broker::front()?, &Namespace::fresh()).await?;
    for refusal in [None, Some(StatusCode::NOT_IMPLEMENTED), Some(StatusCode::SERVICE_UNAVAILABLE)] {
        let namespace = Namespace::fresh();
        let source = ContextSource::start().await?;
        let room = Room::of(&namespace, 1)?;
        let held = room.evolution(&[Reading::new("temperature", 20, 8), Reading::new("temperature", 22, 9)])?;
        let retrieved = format!("{SOURCE_PATH}/{}", room.id);
        for (path, instances) in [
            (SOURCE_PATH, source_answer::temporal_entities(slice::from_ref(&held))),
            (&retrieved, source_answer::temporal_entity(&held)),
        ] {
            let request = || SourceRequest::new(Method::GET, path);
            let declined = source_answer::status(StatusCode::NOT_IMPLEMENTED);
            source.answer_when(request().query("format", "aggregatedValues"), declined).await?;
            let instances = refusal.map_or(instances, source_answer::status);
            source.answer_when(request().without_query("format"), instances).await?;
        }
        let registration = CSourceRegistration::builder(source.endpoint("a")?)
            .id(namespace.registration_id(1)?)
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(room.entity_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
                .build()?])
            .mode(RegistrationMode::Redirect)
            .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let counting = [WINDOW.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")]].concat();
        let querying = [counting.as_slice(), &[("type", room.entity_type.as_str())]].concat();
        for (answer, path) in [
            (raw_temporal::query(&broker, &querying).await?, "$[0]"),
            (raw_temporal::retrieve(&broker, &room.id, &counting).await?, "$"),
        ] {
            if refusal.is_some() {
                expect_that!(answer.status(), eq(StatusCode::NOT_IMPLEMENTED), "{refusal:?} {path}");
            } else {
                expect_that!(answer.status(), eq(StatusCode::OK), "{path}");
                expect_that!(answer.body(), json_equals(&format!("{path}.temperature.totalCount[0][0]"), 2), "{path}");
            }
        }
    }
    Ok(())
}
