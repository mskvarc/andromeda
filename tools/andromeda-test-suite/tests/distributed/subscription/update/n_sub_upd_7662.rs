//! A registration that names another source takes its copies from the one before.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_body,
    namespace::Namespace,
    notification_sink::NotificationSink,
    relayed_copy::accept_copies,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    model::NgsiLdMediaType,
    registration::{CSourceRegistration, EntityInfo, OperationGroup, RegistrationFragment, RegistrationInfo},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: Update Context Source Registration with another `endpoint`, over a Subscription forwarded to the first one,
/// answers 204. The first source is then sent one deletion of the copy it holds, and the second one a copy under another
/// id and no request about the first
/// Clause: 5.9.3.4, 5.8.1.4, 5.8.5.4
/// Recorded: the clauses don't name the case; a copy nobody deletes would go on notifying for ever
#[gtest]
#[tokio::test]
async fn n_sub_upd_7662_a_registration_that_names_another_source_takes_its_copies_from_the_one_before() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let (registration_id, subscription_id) = (namespace.registration_id(1)?, namespace.subscription_id(1)?);
    accept_copies(&source, "first").await?;
    accept_copies(&source, "second").await?;
    let registration = CSourceRegistration::builder(source.endpoint("first")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .operations([OperationGroup::FederationOps])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let placed = source.wait_for_on(Method::POST, "/first/ngsi-ld/v1/subscriptions", 1).await?;
    let [first] = placed.as_slice() else {
        return fail!("the first source is sent one copy, not {}", placed.len());
    };
    let first = forwarded_body::subscription(first)?.id().clone();

    let moved = RegistrationFragment::builder().endpoint(source.endpoint("second")?).build()?;
    broker.registrations().update(&registration_id, &moved).send().await?;

    let deleted = source
        .wait_for_on(Method::DELETE, &format!("/first/ngsi-ld/v1/subscriptions/{first}"), 1)
        .await?;
    expect_that!(deleted, len(eq(1)));
    let placed = source.wait_for_on(Method::POST, "/second/ngsi-ld/v1/subscriptions", 1).await?;
    let ids = placed
        .iter()
        .map(|copy| Ok(forwarded_body::subscription(copy)?.id().clone()))
        .collect::<Result<Vec<_>>>()?;
    expect_that!(ids, elements_are![not(eq(&first))]);
    let about_the_first = source
        .received_matching(&SourceRequest::matching(Method::DELETE, "/second/ngsi-ld/v1/subscriptions/.+"))
        .await?;
    verify_that!(about_the_first, len(eq(0)))
}
