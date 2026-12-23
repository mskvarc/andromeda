//! A filter the version of its source does not know is decided by the broker that placed the copy.

use andromeda_test_suite::{
    body_json::json_absent,
    body_pattern::BodyPattern,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    core_context::core_context,
    forwarded_body,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    problem::answered,
    relayed_copy::{notification_body, placed_copy, register_copy_source_amended, relay},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    model::{APPLICATION_LD_JSON, Entity, NgsiLdMediaType, Scope},
    query::scope_query::ScopeQuery,
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: A Subscription by type with scopeQ /fleet, over an inclusive registration naming `ngsildConformance` 1.3,
/// places a copy without a scopeQ, and a Vehicle without a Scope that the source notifies under it is not relayed,
/// while a Vehicle of the Scope /fleet created on the broker is notified
/// Clause: 4.3.6.6, 4.3.6.8, 5.8.1.4, 5.8.6
/// Recorded: Table 4.3.6.8-1 gives an Entity its Scope from 1.4, so the source cannot decide the scopeQ and the broker
/// that placed the copy does
#[gtest]
#[tokio::test]
async fn n_ntf_pay_7591_a_scope_query_a_1_3_source_does_not_know_is_decided_by_the_placing_broker() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    register_copy_source_amended(&broker, &source, &namespace, "s1", "1.3").await?;
    let _cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .scope_q("/fleet".parse::<ScopeQuery>()?)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let copy = placed_copy(&source, "s1", &vehicle_type).await?;
    expect_that!(copy.body.as_slice(), json_absent("$.scopeQ"));

    let unscoped_id = namespace.urn("Vehicle", "unscoped")?;
    let unscoped = Entity::output_builder()
        .id(unscoped_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 40)
        .build()?;
    let copy_id = forwarded_body::subscription(&copy)?.id().clone();
    let answer = relay(
        &broker,
        &APPLICATION_LD_JSON,
        &notification_body(&namespace, &copy_id, vec![unscoped], core_context()?)?,
    )
    .await?;
    expect_that!(&answer, answered(StatusCode::OK));
    let scoped_id = namespace.urn("Vehicle", "scoped")?;
    let scoped = Entity::builder()
        .id(scoped_id.clone())
        .entity_type(vehicle_type)
        .scope("/fleet".parse::<Scope>()?)
        .property("speed", 40)
        .build()?;
    broker.entities().create(&scoped).send().await?.done()?;

    let notifications = sink.wait_for_at_least_where(1, &[BodyPattern::Contains(scoped_id.to_string())], 1).await?;
    expect_that!(notifications, len(eq(1)));
    expect_that!(sink.received_where(1, &[BodyPattern::Contains(unscoped_id.to_string())]).await?, is_empty());
    Ok(())
}
