//! A throttling withholds a relayed notification inside its window and lets one after it through.

use andromeda_test_suite::{
    body_pattern::BodyPattern,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    core_context::core_context,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    relayed_copy::{notification_body_numbered, placed_copy_id, register_copy_source, relay},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    model::{APPLICATION_LD_JSON, Entity, NgsiLdMediaType},
    subscription::{Endpoint, NotificationParams, Subscription},
};
use std::time::Duration;
use tokio::time::{Instant, sleep_until};

/// The Subscription's `throttling`, in seconds.
const THROTTLING_SECONDS: u32 = 6;

/// How long after the first delivery the endpoint is read for the withheld notification, well inside the window.
const INSIDE_THE_WINDOW: Duration = Duration::from_secs(2);

/// How long after the first delivery the source notifies again, a second past the window.
const PAST_THE_WINDOW: Duration = Duration::from_secs(7);

/// Pins: For a Subscription on broker A with a `throttling` of 6 seconds, over a registration of a context source
/// holding the Vehicle, the first notification the source relays is delivered, the second the source relays inside the
/// window is answered 200 by broker A and not delivered within it, and a third relayed after the window is delivered
/// Clause: 5.2.12, 5.8.6, 5.8.1.4
/// Recorded: clause 5.2.12 sets the least time between two consecutive notifications and leaves open whether one
/// inside the window is dropped or sent once the window ends, so only the window itself is read for its absence
#[gtest]
#[tokio::test]
async fn n_ntf_dlv_6803_a_throttling_withholds_a_relayed_notification_inside_its_window_and_lets_one_after_it_through() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let subscription_id = namespace.subscription_id(1)?;
    register_copy_source(&broker, &source, &namespace, "s1").await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .throttling(THROTTLING_SECONDS)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let _subscription_cleanup = Cleanup::of(&broker).subscription(&subscription_id);
    let copy_id = placed_copy_id(&source, "s1", &vehicle_type).await?;
    let noting = |number: u32, note: &str| -> Result<String> {
        let vehicle = Entity::output_builder()
            .id(vehicle_id.clone())
            .entity_type(vehicle_type.clone())
            .property("note", note)
            .build()?;
        notification_body_numbered(&namespace, number, &copy_id, vec![vehicle], core_context()?)
    };
    let first = relay(&broker, &APPLICATION_LD_JSON, &noting(1, "throttling-first")?).await?;
    expect_that!(&first, answered(StatusCode::OK));
    let first_delivered = sink
        .wait_for_at_least_where(1, &[BodyPattern::Contains("throttling-first".to_owned())], 1)
        .await?;
    let delivered_at = Instant::now();
    expect_that!(first_delivered, len(eq(1)));
    let second = relay(&broker, &APPLICATION_LD_JSON, &noting(2, "throttling-second")?).await?;
    expect_that!(&second, answered(StatusCode::OK));
    sleep_until(delivered_at + INSIDE_THE_WINDOW).await;
    expect_that!(sink.received(1).await?, len(eq(1)));
    sleep_until(delivered_at + PAST_THE_WINDOW).await;
    let third = relay(&broker, &APPLICATION_LD_JSON, &noting(3, "throttling-third")?).await?;
    expect_that!(&third, answered(StatusCode::OK));
    let third_delivered = sink
        .wait_for_at_least_where(1, &[BodyPattern::Contains("throttling-third".to_owned())], 1)
        .await?;
    expect_that!(third_delivered, len(eq(1)));
    Ok(())
}
