//! A durable notification in flight when the broker is killed is sent again under its id once the broker is back.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_process::BrokerProcess,
    broker_role::BrokerRole,
    delivery_queue::DeliveryQueue,
    entity_matcher::has_attribute,
    eventually::retried,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    values_matcher::{has_values, pair},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, Lossless, NgsiLdMediaType},
    query::temporal_query::{self, TemporalProperty},
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};
use std::time::Duration;
use wiremock::{
    Mock,
    ResponseTemplate,
    matchers::{method, path},
};

/// How long the endpoint keeps the first attempt unanswered: far past the broker's five-second notification request
/// timeout, so the attempt is still in flight when the broker is killed a moment after it arrives.
const HELD_ANSWER: Duration = Duration::from_secs(60);

/// Pins: on a broker delivering notifications durably, an Update Attributes moving a Room's temperature from 20 to 21
/// is notified to a Subscription whose endpoint holds the first attempt unanswered; the broker is killed with SIGKILL
/// while that attempt is in flight and started again, and then the endpoint receives the notification a second time,
/// with 21 and with the notification id of the first attempt, the queue records the one delivery as delivered, the
/// Room reads 21, and its Temporal Evolution holds the instances 20 and 21, each once
/// Clause: 5.8.6, 4.3.1
/// Recorded: Andromeda extension, not v1.9.1: durable notification delivery (`notifications.delivery.mode` durable on
/// broker-crashed), whose deliveries commit with the write that owes them; a delivery whose attempt a killed broker
/// never recorded is claimed again once its ten-second lease lapses and repeats the notification under the same id
#[gtest]
#[tokio::test]
async fn a_ntf_dlv_9015_a_durable_notification_in_flight_when_the_broker_is_killed_is_sent_again_under_its_id() -> Result<()> {
    let namespace = Namespace::fresh();
    let process = BrokerProcess::of(BrokerRole::Crashed)?;
    let broker = broker::client(BrokerRole::Crashed)?;
    let queue = DeliveryQueue::of_default_tenant(BrokerRole::Crashed)?;
    let sink = NotificationSink::start().await?;
    sink.mount(
        Mock::given(method("POST"))
            .and(path("/notify/1"))
            .respond_with(ResponseTemplate::new(200).set_delay(HELD_ANSWER))
            .up_to_n_times(1)
            .with_priority(1),
    )
    .await?;
    let room_type = namespace.entity_type("Room")?;
    let room_id = namespace.urn("Room", 1)?;
    let room = Entity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("temperature", 20)
        .build()?;
    broker.entities().create(&room).send().await?.done()?;
    let subscription_id = namespace.subscription_id(1)?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([room_type.as_str()])
        .watched_attributes(["temperature"])
        .notification_triggers([NotificationTrigger::AttributeUpdated])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let fragment = EntityFragment::builder().property("temperature", 21).build()?;
    broker.entities().update_attributes(&room_id, &fragment).send().await?.done()?;
    let held = sink.wait_for_at_least(1, 1).await?;
    process.kill().await?;
    process.start().await?;

    let attempts = sink.wait_for_at_least(1, 2).await?;
    let first = held.first().or_fail()?.entities(Lossless::Normalized)?;
    let repeat = attempts.get(1).or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(repeat.id().to_string(), eq(&first.id().to_string()));
    expect_that!(repeat.data(), each(has_attribute("temperature", any_attribute().value(21))));
    let deliveries = retried(async || {
        let deliveries = queue.deliveries_of(&subscription_id).await?;
        verify_that!(deliveries.iter().all(|delivery| delivery.delivered_at.is_some()), eq(true))?;
        Ok(deliveries)
    })
    .await?;
    expect_that!(deliveries, len(eq(1)));
    let stored = broker.entities().retrieve(&room_id).send().await?;
    expect_that!(stored.body(), has_attribute("temperature", any_attribute().value(21)));
    // Core write history is recorded on this broker; the instances carry no observedAt, so the query selects them by
    // modifiedAt.
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query_values(temporal_query::after("2000-01-01T00:00:00Z".parse()?).time_property(TemporalProperty::ModifiedAt))
        .entity_type(&room_type)
        .attrs(vec!["temperature".parse()?])
        .limit(100)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    expect_that!(
        page.items(),
        each(has_values(
            "temperature",
            all!(len(eq(2)), contains(pair().value(20)), contains(pair().value(21)))
        ))
    );
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
