//! A Create Subscription on a new tenant with an undefined parameter builds no database for the tenant.

use andromeda_test_suite::{config::SuiteConfig, problem::problem, unprovisioned_tenant::UnprovisionedTenant, wire::api_uri};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::CreateSubscription,
    model::{ErrorType, NgsiLdMediaType},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: on the durable broker, a Create Subscription naming a Tenant it does not know, of a valid Subscription, with
/// the query parameter `unknownParameter=1`, answers 400 `InvalidRequest`, and the broker's server then holds no
/// database bearing the Tenant's name and its registry no row for the Tenant
/// Clause: 5.5.10, 5.8.1, 6.3.20
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda refuses a request
/// parameter before it resolves the Tenant a creating request names, so a refused one builds no database
#[gtest]
#[tokio::test]
async fn a_ten_prv_9019_a_create_subscription_on_a_new_tenant_with_an_undefined_parameter_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let notify = SuiteConfig::get()?.unreachable_origin().join("notify")?;
    let subscription = Subscription::builder()
        .id(new.namespace.subscription_id(1)?)
        .entities([new.namespace.entity_type("Vehicle")?.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(notify).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    // Create Subscription defines no parameter, so the typed create is sent to the target as written.
    let request = new
        .client
        .unchecked(&CreateSubscription::builder().subscription(&subscription).build())?
        .uri(api_uri(&new.client, "subscriptions?unknownParameter=1")?);
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest));
    new.expect_unprovisioned().await
}
