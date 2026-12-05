//! A Subscription member written under a term redefining its core term is read as its expansion.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    config::SuiteConfig,
    core_context::core_entry,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, headers::Accept, operation::CreateSubscription},
    model::{Context, ContextEntry, DateTime, ErrorType, InlineContext, Input, NgsiLdMediaType, RawJson},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionId},
};

/// The broker, writing its bodies as application/ld+json under the inline @context `definition` and the Core
/// @context.
fn under(broker: &BrokerClient, definition: &str) -> Result<BrokerClient> {
    Ok(broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(definition.parse::<InlineContext>()?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody))
}

/// Pins: Create Subscription as application/ld+json under a body @context defining `exp` for `expiresAt` with an
/// `@set` container and no type mapping, with `exp` written as `["2099-01-01T00:00:00Z"]`, answers 201, and Retrieve
/// Subscription answers `expiresAt` 2099-01-01T00:00:00Z; under a body @context defining `wa` for `watchedAttributes`
/// with no type mapping, Create Subscription with `wa` written as `["speed"]` answers 400 `BadRequestData` naming
/// `watchedAttributes`, and Retrieve Subscription answers 404
/// Clause: 5.5.7, 5.8.1.4, Table 5.2.12-1, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm)
///
/// The term for `expiresAt` drops its `DateTime` type mapping, so expansion reads the set of one as one plain string,
/// which in the place of `expiresAt` is the date-time. The term for `watchedAttributes` drops its `@vocab` type
/// mapping, so the names expand to string literals, which name no attribute.
#[gtest]
#[tokio::test]
async fn n_sub_cre_9500_a_member_under_a_term_redefining_its_core_term_is_read_as_its_expansion() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let unreachable = config.unreachable_origin().origin().ascii_serialization();
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription = |id: &SubscriptionId| -> Result<Subscription<Input>> {
        Ok(Subscription::builder()
            .id(id.clone())
            .entities([vehicle_type.as_str()])
            .notification(NotificationParams::builder(Endpoint::builder(format!("{unreachable}/notify")).accept(NgsiLdMediaType::Json).build()?).build()?)
            .build()?)
    };
    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));

    let expiring_id = namespace.subscription_id("expiring")?;
    let expiring = subscription(&expiring_id)?;
    let set_term = under(&broker, r#"{"exp": {"@id": "https://uri.etsi.org/ngsi-ld/expiresAt", "@container": "@set"}}"#)?;
    // The model writes `expiresAt` under its core term only, so the member under the term is written as text.
    let expiry: RawJson = r#"["2099-01-01T00:00:00Z"]"#.parse()?;
    let document = UncheckedDocument::try_from(expiring.render())?.set_member("exp", &expiry);
    let request = set_term.unchecked(&CreateSubscription { subscription: &expiring })?.document(&document);
    expect_that!(&set_term.send_unchecked(request).await, answered(StatusCode::CREATED));
    let created = reading.subscriptions().retrieve(&expiring_id).send().await?;
    expect_that!(created.expires_at(), some(eq(&"2099-01-01T00:00:00Z".parse::<DateTime>()?)));
    broker.subscriptions().delete(&expiring_id).send().await?;

    let watching_id = namespace.subscription_id("watching")?;
    let watching = subscription(&watching_id)?;
    let plain_term = under(&broker, r#"{"wa": "https://uri.etsi.org/ngsi-ld/watchedAttributes"}"#)?;
    // The model writes `watchedAttributes` under its core term only, so the member under the term is written as text.
    let names: RawJson = r#"["speed"]"#.parse()?;
    let document = UncheckedDocument::try_from(watching.render())?.set_member("wa", &names);
    let request = plain_term.unchecked(&CreateSubscription { subscription: &watching })?.document(&document);
    expect_that!(
        &plain_term.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("'watchedAttributes'")
    );
    let unstored = reading.with_responses().subscriptions().retrieve(&watching_id).send().await;
    expect_that!(&unstored, answered(StatusCode::NOT_FOUND));
    Ok(())
}
