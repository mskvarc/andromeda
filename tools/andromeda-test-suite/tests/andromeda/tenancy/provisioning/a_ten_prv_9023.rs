//! A Create Context Source Registration Subscription on a new tenant with a malformed q builds no database for the
//! tenant.

use andromeda_test_suite::{config::SuiteConfig, problem::problem, unprovisioned_tenant::UnprovisionedTenant};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::CreateSubscription},
    model::{ErrorType, NgsiLdMediaType, RawJson},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: on the durable broker, a Create Context Source Registration Subscription naming a Tenant it does not know,
/// whose `q` is `(invalidQuery`, answers 400 `BadRequestData`, and the broker's server then holds no database bearing
/// the Tenant's name and its registry no row for the Tenant
/// Clause: 5.5.10, 5.11.2, 5.5.4, 4.9
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, so a refused one builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9023_a_registration_subscription_create_on_a_new_tenant_with_a_malformed_q_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let notify = SuiteConfig::get()?.unreachable_origin().join("notify")?;
    let subscription = Subscription::registration_builder()
        .id(new.namespace.subscription_id(1)?)
        .entities([new.namespace.entity_type("Vehicle")?.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(notify).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    // The model refuses it (invalid query language text at q), so `q` is written as text.
    let q: RawJson = r#""(invalidQuery""#.parse()?;
    let document = UncheckedDocument::try_from(subscription.render())?.set_member("q", &q);
    let request = new
        .client
        .unchecked(&CreateSubscription::builder().subscription(&subscription).build())?
        .document(&document);
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    new.expect_unprovisioned().await
}
