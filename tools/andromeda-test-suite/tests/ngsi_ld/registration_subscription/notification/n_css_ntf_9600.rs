//! A registration subscription's geoQ selects a registration whose geometry was written as a JSON string as it selects
//! the object, and notifies the geometry as the object.

use andromeda_test_suite::{
    body_pattern::BodyPattern,
    broker,
    cleanup::{Cleanup, Removal},
    config::SuiteConfig,
    geometry_strings::Written,
    namespace::Namespace,
    notification_sink::NotificationSink,
    rectangle_polygon::rectangle_polygon,
    registration_geometry_strings::{far_geometries, geometries_of, near_geometries, register_with_geometries},
};
use googletest::prelude::*;
use ngsi_ld::{
    model::NgsiLdMediaType,
    query::geoquery,
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionId},
};
use sonic_rs::{JsonContainerTrait, JsonValueTrait};

/// Pins: a Context Source Registration Subscription to a type whose `geoQ` intersects a box around the gate area of
/// Berlin; creating registrations of that type writing `location`, `observationSpace` and `operationSpace` over Madrid
/// as geometry objects and as their clause 4.7.2 strings, then over the gate as those strings and as those strings in
/// value objects, notifies the two gate registrations alone, in one notification or one each, each holding the three
/// geometry objects written, members and `id` included
/// Clause: 4.7.2, 4.10, 5.2.9, 5.11.2.4, 5.11.7
#[gtest]
#[tokio::test]
async fn n_css_ntf_9600_a_geo_q_selects_and_notifies_a_geometry_written_as_a_json_string_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let config = SuiteConfig::get()?;
    let depot_type = namespace.entity_type("Depot")?;
    let near = near_geometries(&namespace)?;
    let far = far_geometries(&namespace)?;
    let subscription_id = format!("urn:ngsi-ld:Subscription:{namespace}").parse::<SubscriptionId>()?;
    let subscription = Subscription::registration_builder()
        .id(subscription_id.clone())
        .entities([depot_type.as_str()])
        .geo_q(geoquery::intersects(rectangle_polygon(13.2, 52.3, 13.6, 52.7)?).build()?)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.registration_subscriptions().create(&subscription).send().await?;
    let mut cleanup = Cleanup::of(&broker).registration_subscription(&subscription_id);
    let mut expected = Vec::new();
    for (place, geometries, written) in [
        ("madrid", &far, Written::Object),
        ("madrid", &far, Written::Text),
        ("gate", &near, Written::Text),
        ("gate", &near, Written::ValueObject),
    ] {
        let registration_id = namespace.registration_id(format!("{place}-{written:?}").to_lowercase())?;
        let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([EntityInfo::new(depot_type.clone())]).build()?])
            .build()?;
        register_with_geometries(&broker, &registration, geometries, written).await?;
        cleanup.remove(Removal::Registration(registration_id.clone()));
        if place == "gate" {
            expected.push(registration_id.as_str().to_owned());
        }
    }
    // A notification lists every registration it reports (clause 5.11.7): the subscription's own notification,
    // evaluated once both gate registrations committed, reports them together, and each creation reports its own
    // registration otherwise.
    for id in &expected {
        sink.wait_for_at_least_where(1, &[BodyPattern::Contains(format!("\"{id}\""))], 1).await?;
    }
    let mut notified = Vec::new();
    for notification in sink.received(1).await? {
        let body = notification.json()?;
        for registration in body.get("data").and_then(|data| data.as_array()).into_iter().flat_map(|data| data.iter()) {
            let id = registration.get("id").and_then(JsonValueTrait::as_str).unwrap_or_default().to_owned();
            expect_that!(&geometries_of(registration), eq(&near), "{id}");
            notified.push(id);
        }
    }
    notified.sort();
    expected.sort();
    expect_that!(&notified, eq(&expected));
    Ok(())
}
