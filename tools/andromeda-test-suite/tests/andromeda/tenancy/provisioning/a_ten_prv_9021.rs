//! A Create Context Source Registration Subscription on a new tenant whose body is no JSON document builds no
//! database for the tenant.

use andromeda_test_suite::{config::SuiteConfig, problem::problem, unprovisioned_tenant::UnprovisionedTenant};
use bytes::Bytes;
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::CreateSubscription,
    model::{ErrorType, NgsiLdMediaType},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: on the durable broker, a Create Context Source Registration Subscription naming a Tenant it does not know,
/// whose body is `{`, answers 400 `InvalidRequest`, and the broker's server then holds no database bearing the
/// Tenant's name and its registry no row for the Tenant
/// Clause: 5.5.10, 5.11.2, 5.5.4
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, so a refused one builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9021_a_registration_subscription_create_on_a_new_tenant_whose_body_is_no_json_document_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let notify = SuiteConfig::get()?.unreachable_origin().join("notify")?;
    let subscription = Subscription::registration_builder()
        .id(new.namespace.subscription_id(1)?)
        .entities([new.namespace.entity_type("Vehicle")?.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(notify).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    // The body is not JSON, which no typed operation writes, so it replaces the body of the typed create.
    let request = new
        .client
        .unchecked(&CreateSubscription::builder().subscription(&subscription).build())?
        .body(Bytes::from_static(b"{"));
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest));
    new.expect_unprovisioned().await
}
