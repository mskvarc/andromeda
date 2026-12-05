//! A Subscription member read as a value its core member refuses is refused naming the core member.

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
    model::{Context, ContextEntry, ErrorType, InlineContext, NgsiLdMediaType, RawJson},
    subscription::{Endpoint, NotificationParams, Subscription},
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

/// Pins: Create Subscription as application/ld+json under a body @context defining `exp` as a plain term for
/// `expiresAt`, with `exp` written as `"tomorrow"`, answers 400 `BadRequestData` naming `expiresAt`, and Retrieve
/// Subscription answers 404
/// Clause: 5.5.7, 5.8.1.4, Table 5.2.12-1, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm)
///
/// The term for `expiresAt` drops its `DateTime` type mapping, so expansion reads the string as a plain string, which
/// in the place of `expiresAt` is no date-time; the refusal names the member it was read as.
#[gtest]
#[tokio::test]
async fn n_sub_cre_9900_a_member_read_as_a_value_its_core_member_refuses_is_refused_naming_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let unreachable = config.unreachable_origin().origin().ascii_serialization();
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id("tomorrow")?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(format!("{unreachable}/notify")).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    let plain_term = under(&broker, r#"{"exp": "https://uri.etsi.org/ngsi-ld/expiresAt"}"#)?;
    // The model writes `expiresAt` as a date-time under its core term only, so the member under the term is written as
    // text.
    let expiry: RawJson = r#""tomorrow""#.parse()?;
    let document = UncheckedDocument::try_from(subscription.render())?.set_member("exp", &expiry);
    let request = plain_term.unchecked(&CreateSubscription { subscription: &subscription })?.document(&document);
    expect_that!(
        &plain_term.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("'expiresAt'")
    );
    let unstored = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .with_responses()
        .subscriptions()
        .retrieve(&subscription_id)
        .send()
        .await;
    expect_that!(&unstored, answered(StatusCode::NOT_FOUND));
    Ok(())
}
