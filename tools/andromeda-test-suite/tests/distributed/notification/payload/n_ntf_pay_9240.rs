//! A geometry a context source notifies as a JSON string is relayed as its object.

use andromeda_test_suite::{
    body_json::json_equals,
    body_pattern::BodyPattern,
    broker,
    context_source::ContextSource,
    core_context::core_context,
    forwarded_body,
    geometry_strings::gate,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    relayed_copy::{notification_body, placed_copy, register_copy_source, relay},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    model::{APPLICATION_LD_JSON, Entity, NgsiLdMediaType, Property},
    query::EntitySplitting,
    subscription::{Endpoint, NotificationParams, Subscription},
};
use sonic_rs::json;

/// Pins: a Subscription that places a copy on a registered source relays to its subscriber the notification the
/// source sends for an Entity whose `GeoProperty` holds a Polygon with a `bbox`, foreign members and an `id` written
/// as its clause 4.7.2 string, the Polygon answered as the object, members and `id` included
/// Clause: 4.7.2, 5.8.1.4, 5.8.6
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9240_a_geometry_a_source_notifies_as_a_json_string_is_relayed_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let footprint = namespace.suffixed("footprint");
    let polygon = gate(&namespace)?;
    register_copy_source(&broker, &source, &namespace, "s1").await?;
    let subscription = Subscription::builder()
        .id(namespace.subscription_id(1)?)
        .entities([vehicle_type.as_str()])
        .split_entities(EntitySplitting::Whole)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let copy = placed_copy(&source, "s1", &vehicle_type).await?;
    let copy_id = forwarded_body::subscription(&copy)?.id().cloned().or_fail()?;
    let changed = Entity::output_builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .output_attribute(footprint.as_str(), Property::output_builder(1))
        .build()?;
    // The model holds a geometry as its shape, so the source's string is set on the notification as written.
    let mut notification: sonic_rs::Value = sonic_rs::from_str(&notification_body(&namespace, &copy_id, vec![changed], core_context()?)?)?;
    notification["data"][0][footprint.as_str()] = json!({"type": "GeoProperty", "value": polygon.to_string()});
    let answer = relay(&broker, &APPLICATION_LD_JSON, &notification.to_string()).await?;
    expect_that!(&answer, answered(StatusCode::OK));
    let relayed = sink
        .wait_for_at_least_where(1, &[BodyPattern::Selects(format!("$.data[?(@.id == '{vehicle_id}')]").parse()?)], 1)
        .await?;
    let body = &relayed.first().or_fail()?.body;
    expect_that!(body, json_equals(&format!("$.data[0].{footprint}.value"), &polygon));
    Ok(())
}
