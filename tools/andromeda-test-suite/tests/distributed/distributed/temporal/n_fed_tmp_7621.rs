//! Two alike instances a Context Source recorded at two times stay two where its pages part them.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};
use ngsi_ld::{
    http::headers::Accept,
    query::temporal_query::{TemporalProperty, TemporalQuery},
    snapshot::QueryDocument,
};

/// The path the scripted source answers a query at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// The range of the page the source answers from 00:00 on.
const RANGE: &str = "DateTime 2026-11-06T00:00:00Z-2026-11-06T10:00:00Z/*";

/// `room` as the source answers it, with one temperature 5 observed at 08:00 and recorded at `hour`.
fn recorded(room: &Room, hour: u32) -> String {
    format!(
        r#"{{"id": "{}", "type": "{}", "temperature": [{{"type": "Property", "value": 5, "observedAt": "2026-11-06T08:00:00Z",
            "createdAt": "2026-11-06T{hour:02}:00:00Z", "modifiedAt": "2026-11-06T{hour:02}:00:00Z"}}]}}"#,
        room.id, room.entity_type
    )
}

/// Pins: a source recorded a temperature 5 of a Room, observed at 08:00, at 09:00 and again at 12:00. It names neither by an
/// `instanceId`, and answers a read on `createdAt` with 206 up to 10:00, and the second in the answer from 10:00. Broker A
/// holds a 5 observed at 08:00 too. Query Temporal Evolution on `createdAt` with `splitEntities` and `q=temperature==5`
/// answers two temperatures as `temporalValues` and counts two as `aggregatedValues`, and so do a query for the
/// `aggregatedValues` without them and Retrieve. A Snapshot of the query on `createdAt` holds two
/// Clause: 6.3.10, 4.5.5.3, 5.7.4.4, 5.16.1.4
/// Recorded: a page goes on where the one before it ended, so what one source answers on two pages is two instances, and
/// only what two holders answer is one instance twice
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7621_two_alike_instances_on_two_pages_of_a_source_are_two() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room = Room::of(&namespace, 1)?;
    room.hold(&broker, &[Reading::new("temperature", 5, 8)]).await?;

    let counted = format!(
        r#"{{"id": "{}", "type": "{}", "temperature": {{"type": "Property",
            "totalCount": [[2, "2026-11-06T00:00:00Z", "2026-11-06T12:00:00Z"]]}}}}"#,
        room.id, room.entity_type
    );
    for (path, is_query) in [(String::from(SOURCE_PATH), true), (format!("{SOURCE_PATH}/{}", room.id), false)] {
        let json = |status, room: &str| {
            let body = if is_query { format!("[{room}]") } else { room.to_owned() };
            source_answer::text(status, HeaderValue::from_static("application/json"), &body)
        };
        let request = || SourceRequest::new(Method::GET, &path);
        let first = json(StatusCode::PARTIAL_CONTENT, &recorded(&room, 9)).insert_header(CONTENT_RANGE, RANGE);
        source.answer_when(request().query_containing("timeAt", "T00:"), first).await?;
        let rest = json(StatusCode::OK, &recorded(&room, 12));
        source.answer_when(request().query_containing("timeAt", "T10:"), rest).await?;
        let aggregate = request().query("format", "aggregatedValues").priority(1);
        source.answer_when(aggregate, json(StatusCode::OK, &counted)).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

    let selecting = [("type", room.entity_type.as_str())];
    let window = [("timeproperty", "createdAt"), ("timerel", "after"), ("timeAt", "2026-11-06T00:00:00Z")];
    let split = [("splitEntities", "true"), ("q", "temperature==5")];
    let listing = [selecting.as_slice(), &window, &split, &[("format", "temporalValues")]].concat();
    let listed = raw_temporal::query(&broker, &listing).await?;
    expect_that!(listed.status(), eq(StatusCode::OK));
    expect_that!(listed.body(), json_count("$[0].temperature.values", 2));
    let counting = [window.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")]].concat();
    for filter in [&split[..], &[]] {
        let counting = [selecting.as_slice(), &counting, filter].concat();
        let counted = raw_temporal::query(&broker, &counting).await?;
        expect_that!(counted.status(), eq(StatusCode::OK), "{filter:?}");
        expect_that!(counted.body(), json_equals("$[0].temperature.totalCount[0][0]", 2), "{filter:?}");
    }
    let retrieved = raw_temporal::retrieve(&broker, &room.id, &counting).await?;
    expect_that!(retrieved.status(), eq(StatusCode::OK));
    expect_that!(retrieved.body(), json_equals("$.temperature.totalCount[0][0]", 2));

    let on_created_at = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?).with_time_property(TemporalProperty::CreatedAt);
    let query = QueryDocument::temporal_builder(on_created_at).entities([room.entity_type.as_str()]).build()?;
    let snapshot_id = capture(&broker, &namespace, [query]).await?;
    let reader = broker.with_accept(Accept::any());
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let stored = values(reader.on_snapshot(&snapshot_id).temporal(), &room.entity_type, "temperature", window).await?;
    expect_that!(stored, eq(&vec![(room.id.clone(), vec![5, 5])]));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
