//! An MQTT notification a server never acknowledges fails within the request timeout.

use andromeda_test_suite::{
    broker,
    eventually::{Poll, eventually},
    mqtt_server::MqttServer,
    namespace::Namespace,
    outcome::Done,
};
use chrono::{DateTime, TimeDelta, Utc};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};
use std::time::Duration;

/// The front broker's `notifications.delivery.request_timeout`, its default.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// How much longer than [`REQUEST_TIMEOUT`] the failure may take to read back after the creation: evaluating the
/// change, claiming its notification and recording the failure.
const RECORDED_WITHIN: Duration = Duration::from_secs(2);

/// How far the wall clock may fall behind the monotonic clock while the attempt runs. `lastNotification` and
/// `lastFailure` are wall-clock instants of the database server, while the request timeout runs on the broker's
/// monotonic clock, and time synchronisation steps the wall clock against it by a few milliseconds at a time.
const CLOCK_ADJUSTMENT: Duration = Duration::from_millis(100);

/// The least `lastFailure` may follow `lastNotification` by.
const LEAST_ATTEMPT: Duration = REQUEST_TIMEOUT.saturating_sub(CLOCK_ADJUSTMENT);

/// Pins: A notification at `QoS` 1 to an MQTT server that never acknowledges it, from a Subscription whose endpoint
/// names no `timeout`, fails once the 10-second `notifications.delivery.request_timeout` runs out: `lastFailure` reads
/// back within 12 seconds of the creation that triggered it, at least 10 seconds less 100 ms of clock adjustment after
/// `lastNotification`, and the server received the publish
/// Clause: 5.8.6, Table 5.2.15-1
/// Recorded: Andromeda extension, not v1.9.1: `notifications.delivery.request_timeout` (10 seconds, its default, on the
/// front broker) bounds an outgoing notification on every transport, opening its MQTT connection included
#[gtest]
#[tokio::test]
async fn a_ntf_dlv_9014_an_mqtt_notification_a_server_never_acknowledges_fails_within_the_request_timeout() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let server = MqttServer::withholding_acknowledgements().await?;
    let kiosk_type = namespace.entity_type("Kiosk")?;
    let subscription_id = namespace.subscription_id("unacknowledged")?;
    let endpoint = Endpoint::builder(server.endpoint(&format!("{namespace}/kiosk"))?)
        .accept(NgsiLdMediaType::Json)
        .notifier_info("MQTT-QoS", "1")
        .build()?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([kiosk_type.as_str()])
        .notification_triggers([NotificationTrigger::EntityCreated])
        .notification(NotificationParams::builder(endpoint).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let kiosk = Entity::builder().id(namespace.urn("Kiosk", 1)?).entity_type(kiosk_type).build()?;
    broker.entities().create(&kiosk).send().await?.done()?;
    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let failed = eventually(REQUEST_TIMEOUT + RECORDED_WITHIN, || async {
        match reader.subscriptions().retrieve(&subscription_id).send().await {
            Ok(stored) if stored.notification().output().last_failure.is_some() => Poll::Ready(stored),
            Ok(stored) => Poll::Pending(format!("status {:?}", stored.notification().output().status)),
            Err(error) => Poll::Pending(format!("the retrieval failed: {error}")),
        }
    })
    .await?;
    let output = failed.notification().output();
    let attempted_for = output
        .last_failure
        .zip(output.last_notification)
        .map(|(failure, notification)| DateTime::<Utc>::from(failure) - DateTime::<Utc>::from(notification));
    expect_that!(attempted_for, some(ge(TimeDelta::from_std(LEAST_ATTEMPT)?)));
    expect_that!(server.received().await, not(is_empty()));
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
