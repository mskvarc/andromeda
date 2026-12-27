//! A relayed entity of more values than one entity may hold leaves the notification, and the others are notified.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    context_source::ContextSource,
    many_entries::ManyEntries,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    relayed_copy::{notification_text, placed_copy_id, register_copy_source, relay},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    model::{APPLICATION_LD_JSON, NgsiLdMediaType, Representation},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// The numbers the Property of the large Entity holds: more than the 1 000 000 values an Entity may hold by default,
/// and fewer than the 4 000 000 one request body may.
const NUMBERS: usize = 3_900_000;

/// Pins: A relayed notification of an Entity whose Property holds 3 900 000 numbers and of a small one answers 200, and
/// the subscriber is notified of the small Entity only
/// Clause: 5.8.6
/// Recorded: clause 6.3.2 gives a client's Entity that large a 413, and a notified one is held to the same limit
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9933_a_relayed_entity_past_the_value_limit_leaves_the_notification_and_the_others_are_notified() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let large_id = namespace.urn("Vehicle", "large")?;
    let small_id = namespace.urn("Vehicle", "small")?;
    register_copy_source(&broker, &source, &namespace, "s1").await?;
    let subscription = Subscription::builder()
        .id(namespace.subscription_id(1)?)
        .entities([vehicle_type.as_str()])
        .notification(
            NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?)
                .format(Representation::Normalized)
                .build()?,
        )
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let copy_id = placed_copy_id(&source, "s1", &vehicle_type).await?;
    let data = format!(
        "[{},{}]",
        ManyEntries::Numbers.entity(large_id.as_str(), vehicle_type.as_str(), "speed", NUMBERS),
        ManyEntries::Numbers.entity(small_id.as_str(), vehicle_type.as_str(), "speed", 3)
    );
    let answer = relay(&broker, &APPLICATION_LD_JSON, &notification_text(&namespace, &copy_id, &data)?).await?;
    expect_that!(&answer, answered(StatusCode::OK));
    let notifications = sink.wait_for_at_least(1, 1).await?;
    expect_that!(notifications, len(eq(1)));
    let received = notifications.first().or_fail()?;
    expect_that!(&received.body, json_count("$.data", 1));
    expect_that!(&received.body, json_equals("$.data[0].id", small_id.as_str()));
    Ok(())
}
