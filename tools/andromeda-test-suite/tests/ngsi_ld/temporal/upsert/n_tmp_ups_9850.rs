//! A scope written as value objects is the scopes the entity is in.

use andromeda_test_suite::{broker, namespace::Namespace, problem::answered};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateOrUpdateTemporalEvolution},
    model::{Lossless, NgsiLdMediaType, OneOrMany, Property, RawJson, Scope, evolution::TemporalEntity},
};

/// Pins: Create Temporal Evolution of a Vehicle whose scope is `[{"@value": "/<ns>/Madrid"}, {"@value": "/<ns>/Fleet"}]`
/// beside speed observed at 2024-01-01T00:10:00Z answers 201, and Retrieve Entity answers the scope
/// `["/<ns>/Madrid", "/<ns>/Fleet"]`
/// Clause: 4.18, 4.5.6, 5.6.11.4, JSON-LD 1.1 section 9.5, JSON-LD 1.1 API section 6.3.2
///
/// Under a default language compaction writes each Scope as a value object. A value object holds the Scope string and
/// is no Property instance, so the scope states the Scopes the Entity is in rather than a reified Scope history.
#[gtest]
#[tokio::test]
async fn n_tmp_ups_9850_a_scope_written_as_value_objects_is_the_scopes_the_entity_is_in() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let id = namespace.urn("Vehicle", "value-object-scope")?;
    let evolution = TemporalEntity::builder()
        .id(id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .property("speed", Property::builder(10).observed_at("2024-01-01T00:10:00Z".parse()?))
        .build()?;
    let scope: RawJson = format!(r#"[{{"@value": "/{namespace}/Madrid"}}, {{"@value": "/{namespace}/Fleet"}}]"#).parse()?;
    let document = UncheckedDocument::try_from(evolution.render(Lossless::Normalized))?.set_member("scope", &scope);
    let request = broker
        .unchecked(&CreateOrUpdateTemporalEvolution::builder().entity(&evolution).build())?
        .document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(&id).send().await?;
    let madrid = format!("/{namespace}/Madrid").parse::<Scope>()?;
    let fleet = format!("/{namespace}/Fleet").parse::<Scope>()?;
    expect_that!(
        retrieved.body().scope.as_ref().map(OneOrMany::as_slice),
        some(elements_are![eq(&madrid), eq(&fleet)])
    );
    Ok(())
}
