//! A copy the old name of a source does not delete is deleted under its new name.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    relayed_copy::{accept_copies, placed_copy_id, register_copy_source, relay_vehicle},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::NgsiLdMediaType,
    registration::RegistrationFragment,
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: Update Context Source Registration with another `endpoint` answers 204, over a Subscription forwarded to a
/// source that answers each deletion under its first name 503 and is the same broker under the second one. The source
/// is sent a copy under another id, and once four deletions of the first copy have failed, one deletion of that copy
/// under the second name, so it is left with one copy
/// Clause: 5.9.3.4, 5.8.1.4, 5.8.5.4
/// Recorded: the clauses don't name the case; two addresses don't tell whether they lead to two brokers, and a copy
/// nobody deletes would go on notifying for ever
#[gtest]
#[tokio::test]
async fn n_sub_upd_7663_a_copy_the_old_name_of_a_source_does_not_delete_is_deleted_under_the_new_one() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let (registration_id, subscription_id) = (namespace.registration_id(1)?, namespace.subscription_id(1)?);
    let under_the_old_name = SourceRequest::matching(Method::DELETE, "/old/ngsi-ld/v1/subscriptions/.+").priority(1);
    source
        .answer_when(under_the_old_name.clone(), source_answer::status(StatusCode::SERVICE_UNAVAILABLE))
        .await?;
    accept_copies(&source, "new").await?;
    register_copy_source(&broker, &source, &namespace, "old").await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let first = placed_copy_id(&source, "old", &vehicle_type).await?;

    // A copy the broker has no answer for yet may still be on its way, and the old name is then asked about it again.
    expect_that!(&relay_vehicle(&broker, &namespace, &first, 1, 40).await?, answered(StatusCode::OK));

    let renamed = RegistrationFragment::builder().endpoint(source.endpoint("new")?).build()?;
    broker.registrations().update(&registration_id, &renamed).send().await?;

    expect_that!(placed_copy_id(&source, "new", &vehicle_type).await?, not(eq(&first)));
    source.wait_for_on(Method::DELETE, &format!("/new/ngsi-ld/v1/subscriptions/{first}"), 1).await?;
    expect_that!(source.received_matching(&under_the_old_name).await?, len(eq(4)));
    let under_the_new_name = source
        .received_matching(&SourceRequest::matching(Method::DELETE, "/new/ngsi-ld/v1/subscriptions/.+"))
        .await?;
    verify_that!(under_the_new_name, len(eq(1)))
}
