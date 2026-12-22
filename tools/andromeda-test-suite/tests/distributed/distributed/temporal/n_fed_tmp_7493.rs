//! A null in the aggregate of a source is not passed on.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    nth::nth,
    projected_rooms::hourly,
    shared_averages::rooms_at,
    source_answer,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::{http::headers::Accept, model::evolution::AggregationMethod};

/// Pins: over a source whose aggregate of a Room holds a null for the temperature from 08:00, 21 from 09:00, a period
/// bounded by null, and nothing but a null for a String name, and whose aggregate of a second Room holds nothing but that
/// name, Retrieve and Query as `aggregatedValues` avg per hour answer, without a warning, the temperature average 21 from
/// 09:00 alone, an empty avg for each name, and both Rooms
/// Clause: 4.5.0, 4.5.19, 5.7.3.4, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7493_a_null_in_the_aggregate_of_a_source_is_not_passed_on() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room_type = namespace.entity_type("Room")?;
    let measured_id = namespace.urn("Room", 1)?;
    let named_id = namespace.urn("Room", 2)?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    // The typed model holds no null, so the source's answers are text.
    let name = r#""name":{"type":"Property","avg":[[null,"2026-11-06T08:00:00Z","2026-11-06T09:00:00Z"]]}"#;
    let temperature = concat!(
        r#""temperature":{"type":"Property","avg":["#,
        r#"[null,"2026-11-06T08:00:00Z","2026-11-06T09:00:00Z"],"#,
        r#"[21,"2026-11-06T09:00:00Z","2026-11-06T10:00:00Z"],"#,
        r#"[22,"2026-11-06T10:00:00Z",null]]}"#
    );
    let measured = format!(r#"{{"id":"{measured_id}","type":"{room_type}",{temperature},{name}}}"#);
    let named = format!(r#"{{"id":"{named_id}","type":"{room_type}",{name}}}"#);
    let query = "/a/ngsi-ld/v1/temporal/entities";
    for (path, body) in [
        (format!("{query}/{measured_id}"), measured.clone()),
        (format!("{query}/{named_id}"), named.clone()),
        (query.to_owned(), format!("[{measured},{named}]")),
    ] {
        let answer = source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), &body);
        source.answer(Method::GET, &path, answer).await?;
    }
    let start = "2026-11-06T09:00:00Z".parse()?;
    let averaged = || has_aggregate("temperature", AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(21).start(start))));
    let valueless = || has_aggregate("name", AggregationMethod::Avg, len(eq(0)));
    let heads = broker.with_heads().with_accept(Accept::any());
    let retrieved = heads
        .temporal()
        .retrieve_aggregated(&measured_id)
        .selection(hourly(AggregationMethod::Avg)?)
        .send()
        .await?;
    expect_that!(retrieved.outcome.body(), all!(averaged(), valueless()));
    expect_that!(retrieved.head.headers().get("ngsild-warning"), none());
    let retrieved = heads
        .temporal()
        .retrieve_aggregated(&named_id)
        .selection(hourly(AggregationMethod::Avg)?)
        .send()
        .await?;
    expect_that!(retrieved.outcome.body(), valueless());
    let queried = heads
        .temporal()
        .query_aggregated(hourly(AggregationMethod::Avg)?)
        .entity_type(&room_type)
        .send()
        .await?;
    expect_that!(queried.outcome.items(), len(eq(2)));
    for room in queried.outcome.items() {
        expect_that!(room, valueless());
    }
    let measured = queried.outcome.items().iter().find(|room| room.id == measured_id).or_fail()?;
    expect_that!(measured, averaged());
    expect_that!(queried.head.headers().get("ngsild-warning"), none());
    Ok(())
}
