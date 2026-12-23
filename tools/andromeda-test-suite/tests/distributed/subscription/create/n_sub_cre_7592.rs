//! A subscription is not given back to the source it came through when it is updated.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    relayed_copy::{accept_copies, placed_copy_id, register_numbered_copy_source},
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{
        UncheckedDocument,
        headers::{Via, ViaEntry},
        operation::RegisterContextSource,
    },
    model::{NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, EntityInfo, OperationGroup, RegistrationInfo},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: Create Subscription with a Via header listing the `contextSourceAlias` of one of two matching registrations,
/// followed by an Update Subscription without a Via header, places a copy at the source of the other registration and
/// updates it there, and sends the source the Subscription came through nothing
/// Clause: 6.3.18, 5.8.1.4, 5.8.2.4
/// Recorded: Table 6.3.18-2 keeps a request from the brokers it passed through, and a copy placed there by an update
/// would return the Subscription to the broker that forwarded it all the same
#[gtest]
#[tokio::test]
async fn n_sub_cre_7592_an_update_places_no_copy_at_the_source_its_subscription_came_through() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    let came_through = CSourceRegistration::builder(source.endpoint("through")?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .operations([OperationGroup::FederationOps])
        .build()?;
    // The model refuses it (a registration contextSourceAlias), so `contextSourceAlias` is written as text.
    let alias: RawJson = format!(r#""cs-{namespace}""#).parse()?;
    let document = UncheckedDocument::try_from(came_through.render())?.set_member("contextSourceAlias", &alias);
    let request = broker
        .unchecked(&RegisterContextSource::builder().registration(&came_through).build())?
        .document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    accept_copies(&source, "through").await?;
    register_numbered_copy_source(&broker, &source, &namespace, "other", 2).await?;
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .registration(&namespace.registration_id(2)?)
        .subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker
        .with_header(Via::try_from_entries([format!("1.1 cs-{namespace}").parse::<ViaEntry>()?])?)?
        .subscriptions()
        .create(&subscription)
        .send()
        .await?;
    let copy_id = placed_copy_id(&source, "other", &vehicle_type).await?;
    let described = SubscriptionFragment::builder().description("marker-two").build()?;
    broker.subscriptions().update(&subscription_id, &described).send().await?;

    let updated = SourceRequest::new(Method::PATCH, &format!("/other/ngsi-ld/v1/subscriptions/{copy_id}"));
    expect_that!(source.wait_for_matching(&updated, 1).await?, len(eq(1)));
    let through = SourceRequest::any_matching("/through/.*");
    expect_that!(source.received_matching(&through).await?, is_empty());
    Ok(())
}
