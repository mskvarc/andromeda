//! A source that refuses nothing is asked for its aggregates alone while the client leaves no Attribute out.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    shared_averages::{AskedAverage, expect_average, rooms_at},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};

/// Pins: Retrieve and Query as `aggregatedValues` avg naming no Attribute, over a source that answers each with the
/// temperature average 21 of a Room, answer that average, and ask the source for the aggregate once each and for nothing
/// else
/// Recorded: Andromeda configuration, not v1.9.1: `federation.query.aggregation` is `overlapping-instances`
/// Clause: 5.7.3.4, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7478_a_source_is_asked_for_its_aggregates_alone_while_no_attribute_is_named() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let retrieval = format!("/a/ngsi-ld/v1/temporal/entities/{room_id}");
    let query = "/a/ngsi-ld/v1/temporal/entities";
    let room = format!(
        r#"{{"id": "{room_id}", "type": "{room_type}",
            "temperature": {{"type": "Property", "avg": [[21, "2026-11-06T08:00:00Z", "2026-11-06T09:00:00Z"]]}}}}"#
    );
    let json = |body: &str| source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), body);
    source.answer(Method::GET, &retrieval, json(&room)).await?;
    source.answer(Method::GET, query, json(&format!("[{room}]"))).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    expect_average(&broker, (&room_id, &room_type), &AskedAverage::default(), "temperature", 21).await?;
    for path in [retrieval.as_str(), query] {
        let received = source.received_on(Method::GET, path).await?;
        expect_that!(received, len(eq(1)), "at {path}");
        let aggregated = SourceRequest::new(Method::GET, path).query("format", "aggregatedValues");
        expect_that!(source.received_matching(&aggregated).await?, len(eq(1)), "at {path}");
    }
    Ok(())
}
