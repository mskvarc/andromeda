//! A relative identifier in a selector under a body base is refused.

use andromeda_test_suite::{base_identifiers::BaseIdentifiers, broker, config::SuiteConfig, namespace::Namespace, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        ContextDelivery,
        UncheckedDocument,
        operation::{CreateSubscription, QueryEntities, QueryMethod, RegisterContextSource},
    },
    model::{ErrorType, Lossless, NgsiLdMediaType, RawJson},
    query::SelectorType,
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// The detail of the refusal of Query Entities and of Create Subscription whose first selector has a relative `id`.
const SELECTOR_DETAIL: &str = "the request body member 'entities[0].id' does not decode: invalid URI: not a valid URN, URL or IRI";

/// The detail of the refusal of Register Context Source whose entity information has a relative `id`.
const REGISTRATION_DETAIL: &str = "the request body member 'information[0].entities[0].id' does not decode: invalid URI: not a valid URN, URL or IRI";

/// Pins: Query Entities by POST whose `entities` selector, Create Subscription whose `entities` selector, and Register
/// Context Source whose `information` entity selector hold the relative `id` `e1` and the shared type, each under a
/// body @context `[{"@base": <base>}, core]`, answer 400 `BadRequestData`
/// Clause: 5.2.8, 5.2.33, 5.5.4
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9084_a_relative_identifier_in_a_selector_under_a_body_base_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let body_context = broker.with_context(ids.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    let entities: RawJson = format!(r#"[{{"id": "e1", "type": "{}"}}]"#, ids.entity_type).parse()?;
    let selector: SelectorType = ids.entity_type.as_str().parse()?;
    let query = QueryEntities::builder()
        .entity_type(&selector)
        .format(Lossless::Normalized)
        .method(QueryMethod::Post)
        .build();
    let querying = UncheckedDocument::empty().set_text("type", "Query").set_member("entities", &entities);
    let request = body_context.unchecked(&query)?.document(&querying);
    expect_that!(
        &body_context.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(SELECTOR_DETAIL),
        "Query Entities"
    );
    let unreachable = config.unreachable_origin().origin().ascii_serialization();
    let subscription = Subscription::builder()
        .id(namespace.subscription_id("selector")?)
        .entities([ids.entity_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(format!("{unreachable}/notify")).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    let subscribing = UncheckedDocument::try_from(subscription.render())?.set_member("entities", &entities);
    let request = body_context
        .unchecked(&CreateSubscription::builder().subscription(&subscription).build())?
        .document(&subscribing);
    expect_that!(
        &body_context.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(SELECTOR_DETAIL),
        "Create Subscription"
    );
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(namespace.registration_id("selector")?)
        .information([RegistrationInfo::builder().entities([EntityInfo::new(ids.entity_type.clone())]).build()?])
        .build()?;
    let information: RawJson = format!(r#"[{{"entities": [{{"id": "e1", "type": "{}"}}]}}]"#, ids.entity_type).parse()?;
    let registering = UncheckedDocument::try_from(registration.render())?.set_member("information", &information);
    let request = body_context
        .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
        .document(&registering);
    expect_that!(
        &body_context.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(REGISTRATION_DETAIL),
        "Register Context Source"
    );
    Ok(())
}
