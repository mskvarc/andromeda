//! An entity a source leaves out of its aggregates is still answered once an Attribute is left out.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    nth::nth,
    projected_rooms::{Lists, hourly},
    shared_averages::{mixing_units, rooms_at},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Input,
        evolution::{AggregationMethod, TemporalEntity},
    },
};

/// Pins: over a source that holds a Room with a load recorded in two unit codes within the hour, and answers an aggregated
/// query with an empty array instead of refusing it, Query Temporal Evolution of Entities as `aggregatedValues` avg answers
/// the Room's temperature average 21 without a warning under omit=load
/// Clause: 5.7.4.4, 5.7.4.5, 4.21, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7491_an_entity_a_source_leaves_out_of_its_aggregates_is_still_answered() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let query = "/a/ngsi-ld/v1/temporal/entities";
    let nothing: [TemporalEntity<Input>; 0] = [];
    for (request, answer) in [
        (
            SourceRequest::new(Method::GET, query).query("format", "aggregatedValues"),
            source_answer::temporal_entities(&nothing),
        ),
        (
            SourceRequest::new(Method::GET, query).without_query("format"),
            source_answer::temporal_entities(&[mixing_units(&room_id, &room_type, 21)?]),
        ),
    ] {
        source.answer_when(request, answer).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let page = broker
        .with_heads()
        .with_accept(Accept::any())
        .temporal()
        .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
        .entity_type(&room_type)
        .maybe_omit(Lists::omitting("load")?.omit)
        .send()
        .await?;
    expect_that!(page.outcome.items(), len(eq(1)));
    expect_that!(
        page.outcome.items().first().or_fail()?,
        has_aggregate("temperature", AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(21))))
    );
    expect_that!(page.head.headers().get("ngsild-warning"), none());
    Ok(())
}
