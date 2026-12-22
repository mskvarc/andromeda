//! A source's page naming no period is continued where the source stopped.

use andromeda_test_suite::{
    aggregation_matcher::has_aggregate,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    link_header::link_target,
    namespace::Namespace,
    projected_rooms::hourly,
    shared_averages::rooms_at,
    source_answer,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};
use ngsi_ld::{
    http::headers::{Accept, ContentRange, ContentRangeSize, RelationType},
    model::evolution::AggregationMethod,
};

/// Pins: over a source answering the aggregate of a Room 206 with a `Content-Range` ending at 19:00 and an empty avg for
/// its String name, Retrieve as `aggregatedValues` avg per hour answers 206 with that empty avg, a `Content-Range` ending
/// at 19:00 and a `Link` to a next page from there
/// Clause: 4.5.0, 4.5.19, 5.7.3.4, 6.3.10
/// Recorded: clause 6.3.10 defines no request that continues a partial response; Andromeda points a partial retrieve at
/// one with a rel="next" Link
#[gtest]
#[tokio::test]
async fn o_fed_tmp_7495_a_page_of_a_source_naming_no_period_is_continued_where_it_stopped() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room_type = namespace.entity_type("Room")?;
    let room_id = namespace.urn("Room", 1)?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let body = format!(r#"{{"id":"{room_id}","type":"{room_type}","name":{{"type":"Property","avg":[]}}}}"#);
    let partial = source_answer::text(StatusCode::PARTIAL_CONTENT, HeaderValue::from_static("application/json"), &body)
        .insert_header(CONTENT_RANGE, HeaderValue::from_static("DateTime 2026-11-06T00:00:00Z-2026-11-06T19:00:00Z/*"));
    source
        .answer(Method::GET, &format!("/a/ngsi-ld/v1/temporal/entities/{room_id}"), partial)
        .await?;
    let retrieved = broker
        .with_heads()
        .with_accept(Accept::any())
        .temporal()
        .retrieve_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Avg)?)
        .send()
        .await?;
    expect_that!(retrieved.status, eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(retrieved.outcome.body(), has_aggregate("name", AggregationMethod::Avg, len(eq(0))));
    expect_that!(
        retrieved.head.typed::<ContentRange>().valid(),
        some(eq(&ContentRange::try_new(
            "2026-11-06T00:00:00Z".parse()?,
            "2026-11-06T19:00:00Z".parse()?,
            ContentRangeSize::Unknown
        )?))
    );
    expect_that!(
        link_target(retrieved.head.headers(), &RelationType::Next)?,
        some(contains_substring("timeAt=2026-11-06T19%3A00%3A00Z"))
    );
    Ok(())
}
