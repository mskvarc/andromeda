//! A client is answered while a source its Subscription is forwarded to does not answer.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    notification_sink::NotificationSink,
    relayed_copy::{placed_copy_id, register_numbered_copy_source},
    source_answer,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::NgsiLdMediaType,
    registration::{CSourceRegistration, EntityInfo, OperationGroup, RegistrationInfo, RegistrationManagementInfo},
    subscription::{Endpoint, NotificationParams, Subscription},
};
use std::time::{Duration, Instant};

/// The `management.timeout` of the registration whose source does not answer.
const FORWARDING_TIMEOUT_MS: u32 = 50_000;

/// How long that source takes, past the timeout of its registration.
const ANSWERS_AFTER: Duration = Duration::from_secs(120);

/// What the client waits for at most: less than the source is given, and more than the broker takes to answer.
const ANSWERED_WITHIN: Duration = Duration::from_secs(25);

/// Pins: Create Subscription over two matching registrations, one of a source that answers its copy after 120 s and
/// whose `management.timeout` is 50 s, answers 201 within 25 s, and the other source holds its copy
/// Clause: 5.8.1.4, 5.2.34
/// Recorded: clause 5.8.1.4 has the copies placed with the creation and does not say that the client waits for them;
/// Andromeda records each copy before it sends any, waits for half its forwarding timeout and goes on after the answer
#[gtest]
#[tokio::test]
async fn n_sub_cre_7594_a_source_that_does_not_answer_holds_back_neither_the_client_nor_another_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    source
        .answer(
            Method::POST,
            "/hanging/ngsi-ld/v1/subscriptions",
            source_answer::status(StatusCode::CREATED).set_delay(ANSWERS_AFTER),
        )
        .await?;
    let hanging = CSourceRegistration::builder(source.endpoint("hanging")?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .operations([OperationGroup::FederationOps])
        .management(RegistrationManagementInfo::builder().timeout(FORWARDING_TIMEOUT_MS).build()?)
        .build()?;
    broker.registrations().register(&hanging).send().await?;
    register_numbered_copy_source(&broker, &source, &namespace, "answering", 2).await?;
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .registration(&namespace.registration_id(2)?)
        .subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;

    let asked = Instant::now();
    broker.subscriptions().create(&subscription).send().await?;
    expect_that!(asked.elapsed(), lt(ANSWERED_WITHIN));

    expect_that!(placed_copy_id(&source, "answering", &vehicle_type).await, ok(anything()));
    let asked_of_hanging = source.wait_for_on(Method::POST, "/hanging/ngsi-ld/v1/subscriptions", 1).await?;
    verify_that!(asked_of_hanging, len(eq(1)))
}
