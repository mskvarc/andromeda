//! An MQTT server that stops taking publishes leaves the other Subscriptions of its tenant their delivery slots.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    mqtt_server::MqttServer,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, NgsiLdMediaType},
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};
use std::time::Duration;
use tokio::time::{interval, timeout};

/// The Subscriptions notified through the server that withholds every acknowledgement, all over the broker's one
/// connection to it. Under the server's Receive Maximum of one the broker's MQTT client keeps one publish
/// unacknowledged and 64 more in its request queue, so the 70 attempts at the creation of one Kiosk bring the 66th to
/// wait for room in that queue, and their retries 5 seconds later would bring the attempts that hold every slot.
const WITHHELD: u32 = 70;

/// The endpoints' `timeout`, in milliseconds: how long an attempt at that server waits for its acknowledgement.
const ATTEMPT_TIMEOUT_MS: u32 = 500;

/// The Lamps created, one every `LAMP_INTERVAL`: 20 seconds, past the retries that come 5 seconds after the first
/// attempts fail.
const LAMPS: u32 = 20;

/// The pause between two Lamp creations.
const LAMP_INTERVAL: Duration = Duration::from_secs(1);

/// How soon after its creation each Lamp is notified to the answering endpoint.
const NOTIFIED_WITHIN: Duration = Duration::from_secs(5);

/// Pins: Under durable delivery, beside 70 Subscriptions notified at `QoS` 1 through an MQTT server that takes one
/// publish at a time and acknowledges none, a Subscription of the tenant whose endpoint answers at once is notified of
/// each of 20 Lamps created one a second within 5 seconds of its creation
/// Clause: 5.8.6
/// Tenant: private (the deliveries of one tenant share its 20 delivery slots, so the MQTT server would hold back the
/// notifications of every other test in the shared tenant for as long as it is attempted)
/// Recorded: Andromeda extension, not v1.9.1: durable notification delivery (notifications.delivery.mode durable on
/// broker-durable) with its default 20 slots and 5-second first retry, where an MQTT attempt ends by its deadline even
/// once the connection takes no more publishes, and the next attempt opens a new connection
#[gtest]
#[tokio::test]
async fn a_ntf_dlv_9013_an_mqtt_server_that_stops_taking_publishes_leaves_the_other_subscriptions_their_delivery_slots() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker_durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&broker_durable, &namespace).await?;
    let server = MqttServer::withholding_acknowledgements().await?;
    let sink = NotificationSink::start().await?;
    let kiosk_type = namespace.entity_type("Kiosk")?;
    let lamp_type = namespace.entity_type("Lamp")?;
    let mut subscription_ids = Vec::new();
    for n in 1..=WITHHELD {
        let id = namespace.subscription_id(n)?;
        let endpoint = Endpoint::builder(server.endpoint(&format!("{namespace}/kiosk"))?)
            .accept(NgsiLdMediaType::Json)
            .timeout(ATTEMPT_TIMEOUT_MS)
            .notifier_info("MQTT-QoS", "1")
            .build()?;
        let subscription = Subscription::builder()
            .id(id.clone())
            .entities([kiosk_type.as_str()])
            .notification_triggers([NotificationTrigger::EntityCreated])
            .notification(NotificationParams::builder(endpoint).build()?)
            .build()?;
        tenant.subscriptions().create(&subscription).send().await?;
        subscription_ids.push(id);
    }
    let answering_id = namespace.subscription_id("answering")?;
    let answering = Subscription::builder()
        .id(answering_id.clone())
        .entities([lamp_type.as_str()])
        .notification_triggers([NotificationTrigger::EntityCreated])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint("answering")?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    tenant.subscriptions().create(&answering).send().await?;
    subscription_ids.push(answering_id);
    let kiosk = Entity::builder().id(namespace.urn("Kiosk", 1)?).entity_type(kiosk_type).build()?;
    tenant.entities().create(&kiosk).send().await?.done()?;
    let mut pacing = interval(LAMP_INTERVAL);
    for n in 1..=LAMPS {
        pacing.tick().await;
        let lamp = Entity::builder()
            .id(namespace.urn("Lamp", n)?)
            .entity_type(lamp_type.clone())
            .property("lumens", n)
            .build()?;
        tenant.entities().create(&lamp).send().await?.done()?;
        let notified = timeout(NOTIFIED_WITHIN, sink.wait_for_at_least("answering", usize::try_from(n)?)).await;
        verify_that!(notified, ok(ok(len(eq(usize::try_from(n)?)))))?;
    }
    expect_that!(server.received().await, not(is_empty()));
    for id in &subscription_ids {
        tenant.subscriptions().delete(id).send().await?;
    }
    Ok(())
}
