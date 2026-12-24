//! A Context Source several registrations lead to is sent each different request once.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::numbered_rooms_at,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo};

/// Pins: over a Room broker B holds with temperatures at 08:00 and 09:00, and three inclusive registrations of broker B in a
/// tenant of the test's own, Retrieve and Query Temporal Evolution as `temporalValues` answer the two temperatures and
/// send broker B one request each. Retrieve as `aggregatedValues` answers a totalCount of 2 and sends it two requests at
/// most. With a fourth registration whose `contextSourceInfo` adds a header, Retrieve as `temporalValues` sends one
/// request more, which carries the header
/// Clause: 5.7.3.4, 5.7.4.4, 6.3.19
/// Recorded: the retrieval is "forwarded for remote retrieval by matching endpoints", and the registrations name one
/// endpoint
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7680_a_source_of_several_registrations_is_sent_a_request_once() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let broker_b = broker::client(BrokerRole::B)?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    room.hold(&broker_b, &[Reading::new("temperature", 20, 8), Reading::new("temperature", 22, 9)])
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = (1..=4).try_fold(Cleanup::of(&broker), |cleanup, number| {
        namespace.registration_id(number).map(|id| cleanup.registration(&id))
    })?;
    for number in 1..=3 {
        broker
            .registrations()
            .register(&numbered_rooms_at(&namespace, number, relay.endpoint().clone(), None)?)
            .send()
            .await?;
    }
    let to_the_room = SourceRequest::new(Method::GET, &format!("/ngsi-ld/v1/temporal/entities/{}", room.id));
    let to_every_room = SourceRequest::new(Method::GET, "/ngsi-ld/v1/temporal/entities");
    let values = [WINDOW.as_slice(), &[("format", "temporalValues")]].concat();
    for (answer, path) in room.read(&broker, &values).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{path}");
        expect_that!(answer.headers().get("ngsild-warning"), none(), "{path}");
        expect_that!(answer.body(), json_count(&format!("{path}.temperature.values"), 2), "{path}");
    }
    expect_that!(relay.received_matching(&to_the_room).await?, len(eq(1)));
    expect_that!(relay.received_matching(&to_every_room).await?, len(eq(1)));

    let counting = [WINDOW.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")]].concat();
    let counted = raw_temporal::retrieve(&broker, &room.id, &counting).await?;
    expect_that!(counted.status(), eq(StatusCode::OK));
    expect_that!(counted.body(), json_equals("$.temperature.totalCount[0][0]", 2));
    let aggregating = relay.received_matching(&to_the_room).await?.len() - 1;
    expect_that!(aggregating, all!(ge(1), le(2)));

    let marked = CSourceRegistration::builder(relay.endpoint().clone())
        .id(namespace.registration_id(4)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room.entity_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .operations([DistributedOperation::RetrieveTemporal])
        .context_source_info(("x-marked", "yes"))
        .build()?;
    broker.registrations().register(&marked).send().await?;
    let answer = raw_temporal::retrieve(&broker, &room.id, &values).await?;
    expect_that!(answer.body(), json_count("$.temperature.values", 2));
    let sent = relay.received_matching(&to_the_room).await?.split_off(1 + aggregating);
    let marks = sent.iter().filter(|request| request.headers.contains_key("x-marked")).count();
    expect_that!((sent.len(), marks), eq((2, 1)));
    Ok(())
}
