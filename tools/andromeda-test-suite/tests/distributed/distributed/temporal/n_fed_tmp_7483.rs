//! The instances of what a source did not aggregate are asked for by identifier, whatever binding the query arrived on.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    projected_rooms::{Lists, hourly},
    shared_averages::{rooms_at, temperature_at},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{ErrorType, evolution::AggregationMethod},
};

/// Pins: over a source that refuses every aggregate, Query Temporal Evolution of Entities as `aggregatedValues` avg with
/// pick=id,type,temperature by GET and by POST answers the Room it holds, and every request for its whole history, the
/// one without `format` and `lastN`, names the Room
/// Clause: 5.7.4.4, 6.24.3.1
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7483_the_instances_of_an_unaggregated_entity_are_asked_for_by_identifier() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let held = temperature_at(&room_id, &room_type, 0, 21)?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let query = "/a/ngsi-ld/v1/temporal/entities";
    let refusal = source_answer::problem_without_detail(ErrorType::InvalidRequest, "Invalid request", Some(400));
    source
        .answer_when(
            SourceRequest::new(Method::GET, query).query("format", "aggregatedValues"),
            source_answer::problem(StatusCode::BAD_REQUEST, &refusal),
        )
        .await?;
    source
        .answer_when(
            SourceRequest::new(Method::GET, query).without_query("format"),
            source_answer::temporal_entities(&[held]),
        )
        .await?;
    for (method, asked) in [(QueryMethod::Get, 1), (QueryMethod::Post, 2)] {
        let page = broker
            .with_accept(Accept::any())
            .temporal()
            .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
            .entity_type(&room_type)
            .maybe_pick(Lists::picking("id,type,temperature")?.pick)
            .method(method)
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "by {method:?}");
        let whole_history = || SourceRequest::new(Method::GET, query).without_query("format").without_query("lastN");
        expect_that!(source.received_matching(&whole_history()).await?, len(eq(asked)), "by {method:?}");
        let naming_the_room = whole_history().query("id", &room_id);
        expect_that!(source.received_matching(&naming_the_room).await?, len(eq(asked)), "by {method:?}");
    }
    Ok(())
}
