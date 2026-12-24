//! A Subscription two brokers forward to each other ends at the broker it came from.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    eventually::retried,
    forwarded_body,
    forwarded_head::via_hosts,
    namespace::Namespace,
    notification_sink::NotificationSink,
    recording_relay::RecordingRelay,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::{Input, NgsiLdMediaType},
    registration::{CSourceRegistration, EntityInfo, OperationGroup, RegistrationInfo},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};
use url::Url;
use wiremock::Request;

/// The registration of the broker at `endpoint` for the test's `Vehicle`s, which names no `contextSourceAlias`.
fn registration(namespace: &Namespace, number: u32, endpoint: Url) -> Result<CSourceRegistration<Input>> {
    Ok(CSourceRegistration::builder(endpoint)
        .id(namespace.registration_id(number)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(namespace.entity_type("Vehicle")?).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .operations([OperationGroup::FederationOps])
        .build()?)
}

/// The names the `Via` header of `request` lists, in order.
fn chain(request: &Request) -> Vec<String> {
    via_hosts(request).unwrap_or_default().iter().map(ToString::to_string).collect()
}

/// Pins: brokers A and B each hold a registration of the other without a `contextSourceAlias`, at an address the other
/// does not name as its own. Create Subscription on A places one copy at B, whose Via header names A, and B places one
/// at A, whose Via header names A and then B and which A holds. An Update Subscription on A is forwarded with the same
/// two chains and places no further copy
/// Clause: 5.8.1.4, 5.8.2.4, 6.3.18
/// Recorded: a broker passing a request on adds its alias to the Via header, so A finds its own name in the copy that
/// comes back and places it nowhere. A takes that copy: 6.3.18 has the chain "used when determining matching
/// registrations" and refuses no request
#[gtest]
#[tokio::test]
async fn n_sub_cre_7598_a_subscription_two_brokers_forward_to_each_other_ends_where_it_came_from() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker_a, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let sink = NotificationSink::start().await?;
    let (to_a, to_b) = (RecordingRelay::start(BrokerRole::Front)?, RecordingRelay::start(BrokerRole::B)?);
    let aliases = [
        broker_a.with_accept(Accept::any()).source_identity().send().await?.alias.to_string(),
        broker_b.with_accept(Accept::any()).source_identity().send().await?.alias.to_string(),
    ];
    let subscription_id = namespace.subscription_id(1)?;
    broker_a
        .registrations()
        .register(&registration(&namespace, 1, to_b.endpoint().clone())?)
        .send()
        .await?;
    broker_b
        .registrations()
        .register(&registration(&namespace, 2, to_a.endpoint().clone())?)
        .send()
        .await?;
    let _cleanup = (
        Cleanup::of(&broker_a)
            .registration(&namespace.registration_id(1)?)
            .subscription(&subscription_id),
        Cleanup::of(&broker_b).registration(&namespace.registration_id(2)?),
    );
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([namespace.entity_type("Vehicle")?.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker_a.subscriptions().create(&subscription).send().await?;

    let creations = SourceRequest::new(Method::POST, "/ngsi-ld/v1/subscriptions");
    let returned = retried(async || {
        let returned = to_a.received_matching(&creations).await?;
        verify_that!(returned, len(eq(1)))?;
        Ok(returned)
    })
    .await?;
    let forwarded = to_b.received_matching(&creations).await?;
    let [forwarded] = forwarded.as_slice() else {
        return fail!("broker B is sent one copy, not {}", forwarded.len());
    };
    expect_that!(chain(forwarded), eq(&aliases[..1]));
    expect_that!(chain(&returned[0]), eq(&aliases[..]));
    let returned_id = forwarded_body::subscription(&returned[0])?.id().clone();
    retried(async || Ok(broker_a.subscriptions().retrieve(&returned_id).send().await?)).await?;

    let described = SubscriptionFragment::builder().description("marker-two").build()?;
    broker_a.subscriptions().update(&subscription_id, &described).send().await?;
    let updates_of = |copy: &Request| -> Result<SourceRequest> {
        let copy_id = forwarded_body::subscription(copy)?.id().clone();
        Ok(SourceRequest::new(Method::PATCH, &format!("/ngsi-ld/v1/subscriptions/{copy_id}")))
    };
    let (update_of_forwarded, update_of_returned) = (updates_of(forwarded)?, updates_of(&returned[0])?);
    let updated = retried(async || {
        let updated = to_a.received_matching(&update_of_returned).await?;
        verify_that!(updated, len(eq(1)))?;
        Ok(updated)
    })
    .await?;
    expect_that!(chain(&updated[0]), eq(&aliases[..]));
    let update_at_b = to_b.received_matching(&update_of_forwarded).await?;
    expect_that!(update_at_b.iter().map(chain).collect::<Vec<_>>(), elements_are![eq(&aliases[..1])]);
    expect_that!(to_a.received_matching(&creations).await?, len(eq(1)));
    expect_that!(to_b.received_matching(&creations).await?, len(eq(1)));
    Ok(())
}
