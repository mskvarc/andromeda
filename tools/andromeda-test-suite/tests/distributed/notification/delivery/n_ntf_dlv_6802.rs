//! A cooldown withholds a relayed notification inside its window and lets one after it through.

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
use wiremock::{
    Mock,
    ResponseTemplate,
    matchers::{method, path},
};

/// The endpoint's `cooldown`, in milliseconds.
const COOLDOWN_MILLISECONDS: u32 = 8000;

/// How long after the failed delivery the endpoint is read for the withheld notification, well inside the window.
const INSIDE_THE_WINDOW: Duration = Duration::from_secs(2);

/// How long after the failed delivery the source notifies again, a second past the window.
const PAST_THE_WINDOW: Duration = Duration::from_secs(9);

/// Pins: For a Subscription on broker A whose endpoint has a `cooldown` of 8000 ms, over a registration of a context
/// source holding the Vehicle, the first notification the source relays is delivered and answered 500, the second the
/// source relays inside the window is answered 200 by broker A and not delivered, and a third relayed after the window
/// is delivered
/// Clause: Table 5.2.15-1, 5.8.6, 5.8.1.4
/// Recorded: Table 5.2.15-1 opens the window "once a failure has occurred", so the first delivery fails to open it
#[gtest]
#[tokio::test]
async fn n_ntf_dlv_6802_a_cooldown_withholds_a_relayed_notification_inside_its_window_and_lets_one_after_it_through() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let subscription_id = namespace.subscription_id(1)?;
    sink.mount(
        Mock::given(method("POST"))
            .and(path("/notify/1"))
            .respond_with(ResponseTemplate::new(500).set_body_raw("{}", "application/ld+json"))
            .up_to_n_times(1)
            .with_priority(1),
    )
    .await?;
    register_copy_source(&broker, &source, &namespace, "s1").await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(
            NotificationParams::builder(
                Endpoint::builder(sink.endpoint(1)?)
                    .accept(NgsiLdMediaType::Json)
                    .cooldown(COOLDOWN_MILLISECONDS)
                    .build()?,
            )
            .build()?,
        )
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
    let first = relay(&broker, &APPLICATION_LD_JSON, &noting(1, "cooldown-first")?).await?;
    expect_that!(&first, answered(StatusCode::OK));
    sink.wait_for_at_least(1, 1).await?;
    let failed_at = Instant::now();
    let second = relay(&broker, &APPLICATION_LD_JSON, &noting(2, "cooldown-second")?).await?;
    expect_that!(&second, answered(StatusCode::OK));
    sleep_until(failed_at + INSIDE_THE_WINDOW).await;
    expect_that!(sink.received(1).await?, len(eq(1)));
    sleep_until(failed_at + PAST_THE_WINDOW).await;
    let third = relay(&broker, &APPLICATION_LD_JSON, &noting(3, "cooldown-third")?).await?;
    expect_that!(&third, answered(StatusCode::OK));
    let third_delivered = sink
        .wait_for_at_least_where(1, &[BodyPattern::Contains("cooldown-third".to_owned())], 1)
        .await?;
    expect_that!(third_delivered, len(eq(1)));
    expect_that!(sink.received(1).await?, len(eq(2)));
    expect_that!(
        sink.received_where(1, &[BodyPattern::Contains("cooldown-second".to_owned())]).await?,
        is_empty()
    );
    Ok(())
}
