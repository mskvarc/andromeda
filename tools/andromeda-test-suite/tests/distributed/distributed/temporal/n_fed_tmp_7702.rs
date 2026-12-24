//! The pages of an aggregated Retrieve under `lastN` go on where a source stops short.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    followed_link,
    link_header::{link, link_target},
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};
use ngsi_ld::http::headers::RelationType;
use wiremock::ResponseTemplate;

/// The answer of `status` that holds `room` with the temperatures counted over each period from one hour to another, 20
/// the highest of each.
fn counted(status: StatusCode, room: &Room, periods: &[(u32, u32, u32)]) -> ResponseTemplate {
    let triples = |value: fn(u32) -> u32| -> String {
        let triples = periods
            .iter()
            .map(|(count, from, to)| format!(r#"[{}, "2026-11-06T{from:02}:00:00Z", "2026-11-06T{to:02}:00:00Z"]"#, value(*count)));
        triples.collect::<Vec<_>>().join(", ")
    };
    let body = format!(
        r#"{{"id": "{}", "type": "{}", "temperature": {{"type": "Property", "totalCount": [{}], "max": [{}]}}}}"#,
        room.id,
        room.entity_type,
        triples(|count| count),
        triples(|_| 20)
    );
    source_answer::text(status, HeaderValue::from_static("application/json"), &body)
}

/// Pins: a source counts the last three temperatures of a Room before 23:00 over hours, and answers 206 with the hours from
/// 19:00 to 21:00, one temperature in each. Retrieve Temporal Evolution as `aggregatedValues` with lastN=3 under
/// aggrPeriodDuration=PT1H answers 206 with the two, and its `next` 200 with the temperature of 18:00 the source is asked for
/// with lastN=1. It does with `totalCount` and with `max`, whose answer names no `totalCount`
/// Clause: 4.5.19, 5.7.3.4, 6.3.10
/// Recorded: `lastN` is of the instances and not of the periods, so the next page depends on how many the first one is of,
/// which only their `totalCount` says
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7702_a_page_of_periods_a_source_cut_is_followed_by_the_rest_of_the_last_n() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let source = ContextSource::start().await?;
    let room = Room::of(&namespace, 1)?;
    let path = format!("/a/ngsi-ld/v1/temporal/entities/{}", room.id);
    let request = || SourceRequest::new(Method::GET, &path);
    let aggregating = |before: &str| {
        request()
            .query("format", "aggregatedValues")
            .query_containing("aggrMethods", "totalCount")
            .query_containing("timeAt", before)
    };
    let first = counted(StatusCode::PARTIAL_CONTENT, &room, &[(1, 19, 20), (1, 20, 21)]);
    let first = first.insert_header(CONTENT_RANGE, "DateTime 2026-11-06T23:00:00Z-2026-11-06T19:00:00Z/3");
    let rest = || aggregating("T19:").query("lastN", 1);
    source.answer_when(aggregating("T23:").priority(1), first).await?;
    source.answer_when(rest().priority(1), counted(StatusCode::OK, &room, &[(1, 18, 19)])).await?;
    // What the source holds past the page is asked for by its latest instances.
    source
        .answer_when(
            request().without_query("format").priority(2),
            source_answer::temporal_entity(&room.evolution(&[Reading::new("temperature", 20, 18)])?),
        )
        .await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for (method, member) in [("totalCount", "$.temperature.totalCount"), ("max", "$.temperature.max")] {
        let asking = [
            ("timerel", "before"),
            ("timeAt", "2026-11-06T23:00:00Z"),
            ("lastN", "3"),
            ("format", "aggregatedValues"),
            ("aggrMethods", method),
            ("aggrPeriodDuration", "PT1H"),
        ];
        let page = raw_temporal::retrieve(&broker, &room.id, &asking).await?;
        expect_that!(page.status(), eq(StatusCode::PARTIAL_CONTENT), "{method}");
        let next = link(page.headers())?.or_fail()?;
        let last = broker.send_unchecked(followed_link::request(&broker, &next, &RelationType::Next)?).await?;
        expect_that!(last.status(), eq(StatusCode::OK), "{method}");
        expect_that!(link_target(last.headers(), &RelationType::Next)?, none(), "{method}");
        expect_that!(page.body(), json_count(member, 2), "{method}");
        expect_that!(last.body(), json_count(member, 1), "{method}");
        expect_that!(last.body(), json_equals(&format!("{member}[0][1]"), "2026-11-06T18:00:00Z"), "{method}");
        if method != "totalCount" {
            expect_that!(page.body(), json_absent("$.temperature.totalCount"));
            expect_that!(last.body(), json_absent("$.temperature.totalCount"));
        }
    }
    expect_that!(source.received_matching(&rest()).await?, len(eq(2)));
    Ok(())
}
