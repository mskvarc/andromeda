//! A deletion a source gave no verdict on reaches the copy with the next update.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    notification_sink::NotificationSink,
    relayed_copy::{placed_copy_id, register_copy_source},
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    model::NgsiLdMediaType,
    query::q,
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment, SubscriptionMember},
};
use wiremock::{
    Mock,
    ResponseTemplate,
    matchers::{method, path_regex},
};

/// Pins: Update Subscription deleting q answers 204 while the source answers the update of its copy 503, and a later
/// Update Subscription of the description alone patches the copy with the description and with q as the NGSI-LD Null
/// Clause: 5.8.1.4, 5.8.2.4, 5.5.8, 5.8.6
/// Recorded: a 503 leaves open what the copy holds, and the source decides the q it holds (5.8.6), so Andromeda deletes
/// with the next update each member the Subscription lacks
#[gtest]
#[tokio::test]
async fn n_sub_upd_7586_a_deletion_the_source_gave_no_verdict_on_reaches_the_copy_with_the_next_update() -> Result<()> {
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
                .up_to_n_times(1)
                .with_priority(1),
        )
        .await?;
    register_copy_source(&broker, &source, &namespace, "s1").await?;
    let _cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .q(q::attr("speed").gt(10))
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let copy_id = placed_copy_id(&source, "s1", &vehicle_type).await?;
    let unfiltered = SubscriptionFragment::builder().delete(SubscriptionMember::Q).build()?;
    broker.subscriptions().update(&subscription_id, &unfiltered).send().await?;
    let described = SubscriptionFragment::builder().description("marker-two").build()?;
    broker.subscriptions().update(&subscription_id, &described).send().await?;

    let updates = SourceRequest::new(Method::PATCH, &format!("/s1/ngsi-ld/v1/subscriptions/{copy_id}"));
    let patched = source.wait_for_matching(&updates, 2).await?;
    expect_that!(patched, len(eq(2)));
    // The members are read as the source received them: a deletion is what is under test.
    let body = patched.last().or_fail()?.body.as_slice();
    expect_that!(body, json_equals("$.description", "marker-two"));
    expect_that!(body, json_equals("$.q", "urn:ngsi-ld:null"));
    Ok(())
}
