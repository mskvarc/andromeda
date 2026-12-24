//! A Subscription that names the broker in its Via header is placed nowhere, unless it names another tenant of it.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_body,
    namespace::Namespace,
    notification_sink::NotificationSink,
    relayed_copy::register_copy_source,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::{Accept, Via, ViaEntry},
    model::NgsiLdMediaType,
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: over a matching registration without a `contextSourceAlias`, Create Subscription with a Via header listing the
/// broker's own alias and that of another broker answers 201 and places no copy, and neither does an Update Subscription
/// without a Via header; one whose Via header lists the alias of another tenant of the broker places one copy
/// Clause: 5.8.1.4, 5.8.2.4, 6.3.18, 4.3.6.4
/// Recorded: "each Tenant found within each registered Context Source shall be considered separately", so only the
/// tenant the Subscription came back to finds a loop
#[gtest]
#[tokio::test]
async fn n_sub_cre_7599_a_subscription_naming_the_broker_in_its_via_header_is_placed_nowhere() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let own_alias = broker.with_accept(Accept::any()).source_identity().send().await?.alias.to_string();
    register_copy_source(&broker, &source, &namespace, "s1").await?;
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .subscription(&namespace.subscription_id(1)?)
        .subscription(&namespace.subscription_id(2)?);

    for (number, tenant, description) in [
        (1, own_alias.clone(), "returned"),
        (2, format!("{own_alias}~{namespace}"), "from-another-tenant"),
    ] {
        let subscription = Subscription::builder()
            .id(namespace.subscription_id(number)?)
            .description(description)
            .entities([vehicle_type.as_str()])
            .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
            .build()?;
        let hops = [format!("1.1 {tenant}").parse::<ViaEntry>()?, "1.1 broker-elsewhere".parse::<ViaEntry>()?];
        broker
            .with_header(Via::try_from_entries(hops)?)?
            .subscriptions()
            .create(&subscription)
            .send()
            .await?;
        let renamed = SubscriptionFragment::builder().subscription_name("renamed").build()?;
        broker.subscriptions().update(&namespace.subscription_id(number)?, &renamed).send().await?;
    }

    let placed = source.wait_for_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions", 1).await?;
    let descriptions = placed
        .iter()
        .map(|copy| Ok(forwarded_body::subscription(copy)?.description().map(str::to_owned)))
        .collect::<Result<Vec<_>>>()?;
    verify_that!(descriptions, elements_are![some(eq("from-another-tenant"))])
}
