//! The pages of a whole-range aggregate end where a source stops, and count each instance on one of them.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::{Reading, Room},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo};

/// The path the scripted source answers at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// The range the scripted source answers from 00:00 on.
const RANGE: &str = "DateTime 2026-11-06T00:00:00Z-2026-11-06T10:00:00Z/*";

/// `room` as a source answers it that counted one temperature from one hour to another.
fn counted(room: &Room, from: u32, to: u32) -> String {
    format!(
        r#"{{"id": "{}", "type": "{}", "temperature": {{"type": "Property",
            "totalCount": [[1, "2026-11-06T{from:02}:00:00Z", "2026-11-06T{to:02}:00:00Z"]]}}}}"#,
        room.id, room.entity_type
    )
}

/// Pins: Room 1 has a temperature at 08:00 and at 14:00 at broker A, Room 2 the same at broker B. A source that answers
/// `aggregatedValues` from 00:00 with 206 up to 10:00 counts the temperature of 09:00 of Room 3 there, and the one of 13:00
/// in the answer from 10:00, or names no Room in the first answer. Query Temporal Evolution as `aggregatedValues`
/// totalCount from 00:00 answers 206 with the range to 10:00 and one temperature of each Room from 00:00 to 10:00, and of
/// Room 1 and Room 2 alone where the source names none. From 10:00 it answers 200 with one of each. Broker B is sent two
/// requests for the first page, the second for the window up to 10:00, and one for the next
/// Clause: 4.5.19.1, 5.7.4.4, 6.3.10
/// Recorded: an aggregate without `aggrPeriodDuration` is of the whole time range, of which a partial answer has a part
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7557_the_pages_of_a_whole_range_aggregate_count_each_instance_once() -> Result<()> {
    for silent in [false, true] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let relay = RecordingRelay::start(BrokerRole::B)?;
        let source = ContextSource::start().await?;
        let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
        for (room, holder) in rooms.iter().zip([broker.clone(), broker::client(BrokerRole::B)?]) {
            room.hold(&holder, &[Reading::new("temperature", 20, 8), Reading::new("temperature", 20, 14)])
                .await?;
        }
        let json = |status, body: String| source_answer::text(status, HeaderValue::from_static("application/json"), &body);
        let first = if silent {
            String::from("[]")
        } else {
            format!("[{}]", counted(&rooms[2], 0, 10))
        };
        let partial = json(StatusCode::PARTIAL_CONTENT, first).insert_header(CONTENT_RANGE, RANGE);
        let request = || SourceRequest::new(Method::GET, SOURCE_PATH);
        source.answer_when(request().query_containing("timeAt", "T00:"), partial).await?;
        let rest = json(StatusCode::OK, format!("[{}]", counted(&rooms[2], 10, 13)));
        source.answer_when(request().query_containing("timeAt", "T10:"), rest).await?;
        let mut cleanup = Cleanup::of(&broker);
        for (number, endpoint) in (1..).zip([relay.endpoint().clone(), source.endpoint("a")?]) {
            let registration = CSourceRegistration::builder(endpoint)
                .id(namespace.registration_id(number)?)
                .information([RegistrationInfo::builder().entities([EntityInfo::new(rooms[0].entity_type.clone())]).build()?])
                .operations([DistributedOperation::QueryTemporal])
                .build()?;
            broker.registrations().register(&registration).send().await?;
            // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
            // cooldown that opens there holds back a later test's registration naming the same endpoint.
            cleanup = cleanup.registration(&namespace.registration_id(number)?);
        }
        let _registration_cleanup = cleanup;
        let mut asking = [
            ("type", rooms[0].entity_type.as_str()),
            ("timerel", "after"),
            ("timeAt", "2026-11-06T00:00:00Z"),
            ("format", "aggregatedValues"),
            ("aggrMethods", "totalCount"),
        ];
        let page = raw_temporal::query(&broker, &asking).await?;
        expect_that!(page.status(), eq(StatusCode::PARTIAL_CONTENT), "silent: {silent}");
        expect_that!(page.headers()[CONTENT_RANGE].to_str()?, eq(RANGE), "silent: {silent}");
        expect_that!(page.body(), json_count("$", if silent { 2 } else { 3 }), "silent: {silent}");
        asking[2].1 = "2026-11-06T10:00:00Z";
        let rest = raw_temporal::query(&broker, &asking).await?;
        expect_that!(rest.status(), eq(StatusCode::OK), "silent: {silent}");
        expect_that!(rest.body(), json_count("$", 3), "silent: {silent}");
        for (answer, holding, end) in [(&page, if silent { 2 } else { 3 }, "T10:00:00Z"), (&rest, 3, "T14:00:00Z")] {
            for position in 0..holding {
                let triples = format!("$[{position}].temperature.totalCount");
                expect_that!(answer.body(), json_equals(&format!("{triples}[0][0]"), 1), "silent: {silent}, {end}");
                expect_that!(
                    answer.body(),
                    json_equals(&format!("{triples}[0][2]"), format!("2026-11-06{end}")),
                    "silent: {silent}"
                );
                expect_that!(answer.body(), json_absent(&format!("{triples}[1]")), "silent: {silent}, {end}");
            }
        }
        let to_broker_b = || SourceRequest::new(Method::GET, "/ngsi-ld/v1/temporal/entities");
        let sent = relay.received_matching(&to_broker_b().query("type", &rooms[0].entity_type)).await?;
        expect_that!(sent, len(eq(3)), "silent: {silent}");
        let again = to_broker_b().query("timerel", "between").query_containing("endTimeAt", "T10:");
        expect_that!(relay.received_matching(&again).await?, len(eq(1)), "silent: {silent}");
    }
    Ok(())
}
