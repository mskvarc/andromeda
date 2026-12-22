//! A source that aggregates nothing still contributes its instances.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    outcome::Upserted,
    projected_rooms::Lists,
    shared_averages::{AskedAverage, expect_average, rooms_at, temperature_at},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::model::ErrorType;

/// Pins: over a Room broker A holds with temperature 27 and a source with temperature 21, the source answering every
/// aggregated request with 400 and every other one with its instances, Retrieve and Query as `aggregatedValues` avg
/// answer a temperature average of 24 without a warning without a list and under pick, omit and attrs
/// Clause: 5.7.3.4, 5.7.4.4, 5.7.4.5, 4.3.6.1, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7477_a_source_that_refuses_every_aggregate_still_contributes_its_instances() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    broker
        .temporal()
        .create_or_update(&temperature_at(&room_id, &room_type, 30, 27)?)
        .send()
        .await?
        .created()?;
    let retrieval = format!("/a/ngsi-ld/v1/temporal/entities/{room_id}");
    let query = "/a/ngsi-ld/v1/temporal/entities";
    let held = temperature_at(&room_id, &room_type, 0, 21)?;
    let refusal = source_answer::problem_without_detail(ErrorType::InvalidRequest, "Invalid request", Some(400));
    for (path, instances) in [
        (retrieval.as_str(), source_answer::temporal_entity(&held)),
        (query, source_answer::temporal_entities(&[held])),
    ] {
        source
            .answer_when(
                SourceRequest::new(Method::GET, path).query("format", "aggregatedValues"),
                source_answer::problem(StatusCode::BAD_REQUEST, &refusal),
            )
            .await?;
        source
            .answer_when(SourceRequest::new(Method::GET, path).without_query("format"), instances)
            .await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for asked in [
        AskedAverage::default(),
        AskedAverage::under(Lists::picking("id,type,temperature")?),
        AskedAverage::under(Lists::omitting("load")?),
        AskedAverage::naming(vec!["temperature".parse()?]),
    ] {
        expect_average(&broker, (&room_id, &room_type), &asked, "temperature", 24).await?;
    }
    Ok(())
}
