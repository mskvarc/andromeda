//! A source without aggregates has the others asked for instances only where it holds a part of the Entity.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::{Reading, Room, WINDOW},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo};

/// Pins: broker B holds the temperatures 10 and 20 of Room 1 and of Room 2. A source that answers every `aggregatedValues`
/// with 501 holds a temperature 30 of Room 2 alone. Retrieve Temporal Evolution as `aggregatedValues` max and totalCount
/// answers 20 of 2 for Room 1, after one request to broker B and two to the source, and 30 of 3 for Room 2, after two
/// requests to each
/// Clause: 5.7.3.4, 6.3.7
/// Recorded: a 501 says that the source supports no aggregates, whatever it holds. A retrieval names no type, so it
/// reaches the registrations of other Entities too
/// Tenant: private (the registrations of other tests would be asked too)
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7553_the_aggregates_stand_beside_a_source_without_any_that_holds_no_part() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let broker_b = broker::client(BrokerRole::B)?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let source = ContextSource::start().await?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
    for room in &rooms {
        room.hold(&broker_b, &[Reading::new("temperature", 10, 8), Reading::new("temperature", 20, 9)])
            .await?;
    }
    let paths = rooms.each_ref().map(|room| format!("/ngsi-ld/v1/temporal/entities/{}", room.id));
    let held = rooms[1].evolution(&[Reading::new("temperature", 30, 10)])?;
    let instances = [source_answer::status(StatusCode::NOT_FOUND), source_answer::temporal_entity(&held)];
    for (path, instances) in paths.iter().zip(instances) {
        let request = || SourceRequest::new(Method::GET, &format!("/a{path}"));
        source
            .answer_when(
                request().query("format", "aggregatedValues"),
                source_answer::status(StatusCode::NOT_IMPLEMENTED),
            )
            .await?;
        source.answer_when(request().without_query("format"), instances).await?;
    }
    let mut cleanup = Cleanup::of(&broker);
    for (number, endpoint) in (1..).zip([relay.endpoint().clone(), source.endpoint("a")?]) {
        let registration = CSourceRegistration::builder(endpoint)
            .id(namespace.registration_id(number)?)
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(namespace.entity_type("Room")?)])
                .build()?])
            .operations([DistributedOperation::RetrieveTemporal])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        cleanup = cleanup.registration(&namespace.registration_id(number)?);
    }
    let _registration_cleanup = cleanup;
    let asking = [WINDOW.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", "max,totalCount")]].concat();
    for ((room, path), (highest, count, sent)) in rooms.iter().zip(&paths).zip([(20, 2, 1), (30, 3, 2)]) {
        let answer = raw_temporal::retrieve(&broker, &room.id, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{path}");
        expect_that!(answer.body(), json_equals("$.temperature.max[0][0]", highest), "{path}");
        expect_that!(answer.body(), json_equals("$.temperature.totalCount[0][0]", count), "{path}");
        expect_that!(relay.received_matching(&SourceRequest::new(Method::GET, path)).await?, len(eq(sent)), "{path}");
        expect_that!(source.received_on(Method::GET, &format!("/a{path}")).await?, len(eq(2)), "{path}");
    }
    Ok(())
}
