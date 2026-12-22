//! A source that fails the aggregated query is not asked again.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    projected_rooms::{Lists, hourly},
    shared_averages::rooms_at,
    source_answer,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{
        ResponseHead,
        headers::{Accept, NgsiLdWarnings},
    },
    model::evolution::AggregationMethod,
};

/// Pins: Query Temporal Evolution of Entities as `aggregatedValues` avg with pick=id,type,temperature, over a source that
/// answers 503, asks it once and answers one `NGSILD-Warning`
/// Clause: 5.7.4.4, 6.3.17
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7484_a_source_that_fails_the_aggregated_query_is_not_asked_again() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room_type = namespace.entity_type("Room")?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let query = "/a/ngsi-ld/v1/temporal/entities";
    source
        .answer(Method::GET, query, source_answer::status(StatusCode::SERVICE_UNAVAILABLE))
        .await?;
    let page = broker
        .with_heads()
        .with_accept(Accept::any())
        .temporal()
        .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
        .entity_type(&room_type)
        .maybe_pick(Lists::picking("id,type,temperature")?.pick)
        .send()
        .await?;
    expect_that!(page.outcome.items(), is_empty());
    let warnings = ResponseHead::new(page.head.headers().clone())
        .typed::<NgsiLdWarnings>()
        .into_valid()
        .or_fail()?;
    expect_that!(warnings.iter().count(), eq(1));
    expect_that!(source.received_on(Method::GET, query).await?, len(eq(1)));
    Ok(())
}
