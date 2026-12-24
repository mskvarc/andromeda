//! A Retrieve of a history longer than a page of its source asks for each page once.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    filtered_history::{OTHERS, Others, evolution},
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// Pins: broker B holds a Room with 450 `other`, five pages of a history, and four `level`, and broker A the same Room with
/// four `level` alone. Retrieve Temporal Evolution of the Room at broker A as `aggregatedValues` totalCount counts the 450
/// and eight `level`, and sends broker B six requests: one for its own aggregate, and one for each page of the instances
/// Clause: 5.7.3.4, 6.3.10
/// Recorded: a partial answer names the rest of its history twice, by the end of its `Content-Range` and by a `next`
/// pointer, and either leads to every page that follows
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7627_a_retrieve_asks_for_each_page_of_a_history_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let whole = evolution(&room, Others::Held)?;
    broker::client(BrokerRole::B)?.temporal().create_or_update(&whole).send().await?;
    broker.temporal().create_or_update(&evolution(&room, Others::Absent)?).send().await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, relay.endpoint().clone(), None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

    let counting = [("format", "aggregatedValues"), ("aggrMethods", "totalCount")];
    let answer = raw_temporal::retrieve(&broker, &room.id, &[WINDOW.as_slice(), &counting].concat()).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    expect_that!(answer.body(), json_equals("$.other.totalCount[0][0]", OTHERS));
    expect_that!(answer.body(), json_equals("$.level.totalCount[0][0]", 8));
    let asked = SourceRequest::new(Method::GET, &format!("/ngsi-ld/v1/temporal/entities/{}", room.id));
    expect_that!(relay.received_matching(&asked).await?, len(eq(6)));
    Ok(())
}
