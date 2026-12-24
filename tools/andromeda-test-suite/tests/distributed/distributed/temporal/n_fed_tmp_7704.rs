//! Where a source stops short of the aggregates of a Room, the pages of the Retrieve still count every instance held here.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    followed_link,
    link_header::{link, link_target},
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};
use ngsi_ld::{http::headers::RelationType, model::ErrorType};
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value};
use wiremock::ResponseTemplate;

/// The answer of `status` that holds `room` with the temperatures counted over each period from one hour to another.
fn counted(status: StatusCode, room: &Room, periods: &[(u32, u32, u32)]) -> ResponseTemplate {
    let triples: Vec<String> = periods
        .iter()
        .map(|(count, from, to)| format!(r#"[{count}, "2026-11-06T{from:02}:00:00Z", "2026-11-06T{to:02}:00:00Z"]"#))
        .collect();
    let body = format!(
        r#"{{"id": "{}", "type": "{}", "temperature": {{"type": "Property", "totalCount": [{}]}}}}"#,
        room.id,
        room.entity_type,
        triples.join(", ")
    );
    source_answer::text(status, HeaderValue::from_static("application/json"), &body)
}

/// The broker of a tenant that holds a Room with temperatures at 01:00, 05:00 and 09:00, beside a source that answers the
/// aggregates from 00:00 on with 206 up to `stop`, one temperature in them, and the ones from a later instant on without
/// one. It fails every request for instances.
async fn read_beside_a_source_stopping_at(namespace: &Namespace, stop: &str, period: Option<(&str, &str)>) -> Result<Vec<Vec<(i64, String)>>> {
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
    let broker = broker::private_tenant(&broker::front()?, namespace).await?;
    let source = ContextSource::start().await?;
    let room = Room::of(namespace, 1)?;
    room.hold(&broker, &[1, 5, 9].map(|hour| Reading::new("temperature", 20, hour))).await?;
    let path = format!("/a/ngsi-ld/v1/temporal/entities/{}", room.id);
    let request = || SourceRequest::new(Method::GET, &path);
    let first = if period.is_some() {
        counted(StatusCode::PARTIAL_CONTENT, &room, &[])
    } else {
        counted(StatusCode::PARTIAL_CONTENT, &room, &[(1, 0, 6)])
    };
    let first = first.insert_header(CONTENT_RANGE, format!("DateTime 2026-11-06T00:00:00Z-2026-11-06{stop}/*"));
    let missing = source_answer::problem_without_detail(ErrorType::ResourceNotFound, "no such room", Some(404));
    let failing = source_answer::problem_without_detail(ErrorType::InternalError, "down", Some(500));
    let aggregating = || request().query("format", "aggregatedValues");
    for (request, answer) in [
        (aggregating().query_containing("timeAt", "T00:").priority(1), first),
        (aggregating().priority(2), source_answer::problem(StatusCode::NOT_FOUND, &missing)),
        (request().priority(3), source_answer::problem(StatusCode::INTERNAL_SERVER_ERROR, &failing)),
    ] {
        source.answer_when(request, answer).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let asking = [
        WINDOW.as_slice(),
        &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")],
        period.as_slice(),
    ]
    .concat();
    let mut page = raw_temporal::retrieve(&broker, &room.id, &asking).await?;
    let mut pages = Vec::new();
    loop {
        pages.push(counts(page.body())?);
        if link_target(page.headers(), &RelationType::Next)?.is_none() {
            return Ok(pages);
        }
        let next = link(page.headers())?.or_fail()?;
        page = broker.send_unchecked(followed_link::request(&broker, &next, &RelationType::Next)?).await?;
    }
}

/// The number and the start of each period of the temperature `page` counts.
fn counts(page: &[u8]) -> Result<Vec<(i64, String)>> {
    let page: Value = sonic_rs::from_slice(page)?;
    let triples = page.pointer(["temperature", "totalCount"]).and_then(|triples| triples.as_array());
    let counted = |triple: &Value| Some((triple.get(0)?.as_i64()?, triple.get(1)?.as_str()?.to_owned()));
    Ok(triples.into_iter().flatten().filter_map(counted).collect())
}

/// Pins: broker A holds a Room with temperatures at 01:00, 05:00 and 09:00. A source answers its aggregates from 00:00
/// with 206 and holds nothing of the rest. Where it stops at 06:00, counts one temperature and fails the request for its
/// instances, Retrieve Temporal Evolution as `aggregatedValues` totalCount from 00:00 counts the two temperatures before
/// 06:00 on the first page and the one of 09:00 on the next. Where it stops at 01:30 and counts none, the hours of
/// aggrPeriodDuration=PT1H from 01:00, 05:00 and 09:00 are answered, each with its temperature
/// Clause: 4.5.19.1, 5.7.3.4, 6.3.10
/// Recorded: a page ends where the least far answer does. An aggregate that reaches past it is computed again over the
/// page, and a period that does is on the next one, which opens where the period starts
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7704_the_pages_beside_a_source_that_stops_short_count_what_is_held_here() -> Result<()> {
    let at = |hour: u32| format!("2026-11-06T{hour:02}:00:00Z");
    let whole = read_beside_a_source_stopping_at(&Namespace::fresh(), "T06:00:00Z", None).await?;
    expect_that!(whole, eq(&vec![vec![(2, at(0))], vec![(1, at(6))]]));
    let hourly = read_beside_a_source_stopping_at(&Namespace::fresh(), "T01:30:00Z", Some(("aggrPeriodDuration", "PT1H"))).await?;
    let every: Vec<(i64, String)> = hourly.concat();
    expect_that!(every, eq(&vec![(1, at(1)), (1, at(5)), (1, at(9))]));
    Ok(())
}
