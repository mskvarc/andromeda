//! A replacement retyping a respond async create at once keeps both types.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    evolution_matcher::has_evolution,
    identity_matcher::has_id,
    namespace::Namespace,
    nth::nth,
    outcome::Done,
    respond_async::{async_applied, respond_async},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::BatchCreate},
    model::{Entity, NgsiLdMediaType, Property},
    query::temporal_query,
};

/// Pins: on the broker defaults, Replace Entity typing a Sensor as a Probe with v 2, sent straight after a Batch
/// Entity Create answered 201 with Preference-Applied: respond-async of the Sensor with v 1, leaves Retrieve Temporal
/// Evolution answering the types Sensor and Probe and v 1 and v 2 once each, and a temporal query on either type
/// answering the Entity, whether the queued history is applied yet or not
/// Clause: 4.3.1, 4.5.6, 5.6.11.4, 5.6.18.4, 5.7.3, 5.7.4.4
/// Recorded: Prefer: respond-async on batch operations (IETF RFC 7240 section 4.1) queues the history the create
/// adds; the replacement records its own history behind it, and since no operation removes a type from a Temporal
/// Evolution (clauses 5.6.11.4 and 5.6.12.4 only add), the evolution holds the type each of them recorded
#[gtest]
#[tokio::test]
async fn a_tmp_cwh_0038_a_replacement_retyping_a_respond_async_create_at_once_keeps_both_types() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sensor_id = namespace.urn("Sensor", 1)?;
    let sensor_type = namespace.entity_type("Sensor")?;
    let probe_type = namespace.entity_type("Probe")?;
    let entities = [Entity::builder()
        .id(sensor_id.clone())
        .entity_type(sensor_type.clone())
        .property("v", Property::builder(1).observed_at("2026-07-01T00:00:00Z".parse()?))
        .build()?];
    let request = respond_async(broker.unchecked(&BatchCreate::builder().entities(&entities).build())?);
    let answer = broker.send_unchecked(request).await;
    expect_that!(&answer, async_applied(StatusCode::CREATED));
    let replacement = Entity::builder()
        .id(sensor_id.clone())
        .entity_type(probe_type.clone())
        .property("v", Property::builder(2).observed_at("2026-07-02T00:00:00Z".parse()?))
        .build()?;
    broker.entities().replace(&replacement).send().await?.done()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&sensor_id)
        .temporal_q(temporal_query::after("2026-01-01T00:00:00Z".parse()?))
        .send()
        .await?;
    let evolution = retrieved.body();
    expect_that!(evolution.entity_type.as_slice(), len(eq(2)));
    expect_that!(evolution.entity_type.as_slice(), contains(eq(&sensor_type)));
    expect_that!(evolution.entity_type.as_slice(), contains(eq(&probe_type)));
    expect_that!(
        evolution,
        has_evolution("v", all!(len(eq(2)), nth(0, property().value(1)), nth(1, property().value(2))))
    );
    for entity_type in [&sensor_type, &probe_type] {
        let page = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .temporal()
            .query(temporal_query::after("2026-01-01T00:00:00Z".parse()?))
            .entity_type(entity_type)
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)));
        expect_that!(page.items(), nth(0, has_id(&sensor_id)));
    }
    Ok(())
}
