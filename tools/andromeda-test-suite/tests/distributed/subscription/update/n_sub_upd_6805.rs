//! A member deleted by update leaves a 1.5 source with the copy that holds it.

use andromeda_test_suite::{
    body_json::json_absent,
    broker,
    context_source::ContextSource,
    forwarded_body,
    namespace::Namespace,
    notification_sink::NotificationSink,
    relayed_copy::{placed_copy_id, register_copy_source_amended},
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    model::NgsiLdMediaType,
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment, SubscriptionMember},
};

/// Pins: Update Subscription deleting `expiresAt`, at a source whose registration names `ngsildConformance` 1.5,
/// places a copy without `expiresAt` under another id, deletes the first copy and patches none
/// Clause: 4.3.6.6, 5.8.1.4, 5.8.2.4, 5.5.8
/// Recorded: clause 4.3.6.6 amends the forwarded payload to the source's version; V1.5.1 clause 5.5.8 deletes no
/// member and its clause 5.5.4 refuses any null member value, so a source that is sent the update without the
/// deletion keeps the `expiresAt` and stops notifying when it passes
#[gtest]
#[tokio::test]
async fn n_sub_upd_6805_a_member_deleted_by_update_leaves_a_1_5_source_with_the_copy_that_holds_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    register_copy_source_amended(&broker, &source, &namespace, "s1", "1.5").await?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .expires_at("2099-01-01T00:00:00Z".parse()?)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let copy_id = placed_copy_id(&source, "s1", &vehicle_type).await?;
    let fragment = SubscriptionFragment::builder().delete(SubscriptionMember::ExpiresAt).build()?;
    broker.subscriptions().update(&subscription_id, &fragment).send().await?;
    let withdrawn = source
        .wait_for_on(Method::DELETE, &format!("/s1/ngsi-ld/v1/subscriptions/{copy_id}"), 1)
        .await?;
    expect_that!(withdrawn, len(eq(1)));
    let placed = source.received_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions").await?;
    expect_that!(placed, len(eq(2)));
    let again = placed.last().or_fail()?;
    expect_that!(forwarded_body::subscription(again)?.id(), not(eq(&copy_id)));
    expect_that!(again.body.as_slice(), json_absent("$.expiresAt"));
    let patches = SourceRequest::matching(Method::PATCH, "/s1/ngsi-ld/v1/subscriptions/.+");
    expect_that!(source.received_matching(&patches).await?, is_empty());
    Ok(())
}
