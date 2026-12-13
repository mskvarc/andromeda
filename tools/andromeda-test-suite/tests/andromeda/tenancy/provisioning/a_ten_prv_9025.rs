//! A valid Create Context Source Registration Subscription on a new tenant builds the tenant's database and
//! registers it.

use andromeda_test_suite::{config::SuiteConfig, paced_resend::resent_while_paced, problem::answered, unprovisioned_tenant::UnprovisionedTenant};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: on the durable broker, a Create Context Source Registration Subscription of Vehicles naming a Tenant it does
/// not know answers 201, the broker's server then holds one database bearing the Tenant's name, the one its registry
/// row names, and Retrieve Context Source Registration Subscription on the Tenant answers the Subscription
/// Clause: 5.5.10, 5.11.2, 5.11.4
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda builds the database of
/// a Tenant a creating request names once the request is admitted, and registers the Tenant
#[gtest]
#[tokio::test]
async fn a_ten_prv_9025_a_valid_registration_subscription_create_on_a_new_tenant_builds_its_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let notify = SuiteConfig::get()?.unreachable_origin().join("notify")?;
    let subscription_id = new.namespace.subscription_id(1)?;
    let subscription = Subscription::registration_builder()
        .id(subscription_id.clone())
        .entities([new.namespace.entity_type("Vehicle")?.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(notify).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    let created = resent_while_paced(async || new.client.with_responses().registration_subscriptions().create(&subscription).send().await).await;
    expect_that!(&created, answered(StatusCode::CREATED));
    new.expect_provisioned().await?;
    let retrieved = new
        .client
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registration_subscriptions()
        .retrieve(&subscription_id)
        .send()
        .await?;
    expect_that!(retrieved.id(), eq(&subscription_id));
    Ok(())
}
