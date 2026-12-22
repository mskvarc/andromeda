//! A source that refuses nothing is asked for its aggregates alone while the client leaves no Attribute out.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    problem::{answered, problem},
    projected_rooms::hourly,
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{
        ErrorType,
        Input,
        evolution::{AggregationMethod, TemporalEntity},
    },
};

/// Pins: Retrieve and Query as `aggregatedValues` avg naming no Attribute, over a source that answers them 404 and an empty
/// array, ask it for the aggregate once each and for nothing else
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
    let nothing: [TemporalEntity<Input>; 0] = [];
    source.answer(Method::GET, &retrieval, source_answer::status(StatusCode::NOT_FOUND)).await?;
    source.answer(Method::GET, query, source_answer::temporal_entities(&nothing)).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let reading = broker.with_responses().with_accept(Accept::any());
    let selection = || hourly(AggregationMethod::Avg);
    let retrieved = reading.temporal().retrieve_aggregated(&room_id).selection(selection()?).send().await;
    expect_that!(&retrieved, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound));
    let queried = reading.temporal().query_aggregated(selection()?).entity_type(&room_type).send().await;
    expect_that!(&queried, answered(StatusCode::OK));
    for path in [retrieval.as_str(), query] {
        let received = source.received_on(Method::GET, path).await?;
        expect_that!(received, len(eq(1)), "at {path}");
        let aggregated = SourceRequest::new(Method::GET, path).query("format", "aggregatedValues");
        expect_that!(source.received_matching(&aggregated).await?, len(eq(1)), "at {path}");
    }
    Ok(())
}
