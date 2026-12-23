//! A copy that missed an update relays only the changes its subscription asks for.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    identity_matcher::has_id,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    relayed_copy::{notification_text_numbered, placed_copy_id, register_copy_source, relay},
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::{APPLICATION_LD_JSON, Lossless, NgsiLdMediaType},
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription, SubscriptionFragment},
};
use wiremock::{
    Mock,
    ResponseTemplate,
    matchers::{method, path_regex},
};

/// Pins: Update Subscription setting `notificationTrigger` to `entityDeleted` while the source answers the update of
/// its copy 503; a changed Vehicle the source then notifies under the copy is not relayed, and the deletion of a
/// Vehicle it notifies is
/// Clause: 5.8.6, 5.8.1.4, 5.8.2.4
/// Recorded: the source goes on notifying by the triggers the subscriber replaced until it takes the update, and what
/// it notifies tells a deletion from any other change
#[gtest]
#[tokio::test]
async fn n_ntf_trg_7593_a_copy_that_missed_an_update_relays_only_the_changes_its_subscription_asks_for() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    source
        .mount(
            Mock::given(method("PATCH"))
                .and(path_regex("^/s1/ngsi-ld/v1/subscriptions/.+$"))
                .respond_with(ResponseTemplate::new(503))
                .with_priority(1),
        )
        .await?;
    register_copy_source(&broker, &source, &namespace, "s1").await?;
    let _cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let copy_id = placed_copy_id(&source, "s1", &vehicle_type).await?;
    let deletions_only = SubscriptionFragment::builder()
        .notification_triggers([NotificationTrigger::EntityDeleted])
        .build()?;
    broker.subscriptions().update(&subscription_id, &deletions_only).send().await?;
    source
        .wait_for_matching(&SourceRequest::new(Method::PATCH, &format!("/s1/ngsi-ld/v1/subscriptions/{copy_id}")), 1)
        .await?;

    // A deleted entity holds its deletedAt alone, which the entity model does not write, so the data is written as text.
    let (changed_id, deleted_id) = (namespace.urn("Vehicle", "changed")?, namespace.urn("Vehicle", "deleted")?);
    let changed = format!(r#"[{{"id":"{changed_id}","type":"{vehicle_type}","speed":{{"type":"Property","value":40}}}}]"#);
    let deleted = format!(r#"[{{"id":"{deleted_id}","type":"{vehicle_type}","deletedAt":"2026-10-06T12:00:00Z"}}]"#);
    for (number, data) in [(1, changed), (2, deleted)] {
        let body = notification_text_numbered(&namespace, number, &copy_id, &data)?;
        let answer = relay(&broker, &APPLICATION_LD_JSON, &body).await?;
        expect_that!(&answer, answered(StatusCode::OK));
    }
    let notifications = sink.wait_for_at_least(1, 1).await?;
    expect_that!(notifications, len(eq(1)));
    let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(notification.data().as_slice(), elements_are![has_id(&deleted_id)]);
    Ok(())
}
