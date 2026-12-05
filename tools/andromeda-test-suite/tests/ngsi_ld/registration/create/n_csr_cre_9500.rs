//! A registration member written under a term redefining its core term is read as its expansion.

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
    http::{ContextDelivery, UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{Context, ContextEntry, DateTime, ErrorType, InlineContext, Input, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, EntityInfo, RegistrationId, RegistrationInfo},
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

/// Pins: Create Context Source Registration as application/ld+json under a body @context defining `exp` for
/// `expiresAt` with an `@set` container and no type mapping, with `exp` written as `["2099-01-01T00:00:00Z"]`,
/// answers 201, and Retrieve Context Source Registration answers `expiresAt` 2099-01-01T00:00:00Z; under a body
/// @context defining `props` for `propertyNames` with no type mapping, Create Context Source Registration with an
/// `information` entry writing `props` as `["speed"]` answers 400 `BadRequestData` naming `propertyNames`, and
/// Retrieve Context Source Registration answers 404
/// Clause: 5.5.7, 5.9.2, Table 5.2.9-1, Table 5.2.10-1, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm)
///
/// The term for `expiresAt` drops its `DateTime` type mapping, so expansion reads the set of one as one plain string,
/// which in the place of `expiresAt` is the date-time. The term for `propertyNames` drops its `@vocab` type mapping,
/// so the names expand to string literals, which name no attribute.
#[gtest]
#[tokio::test]
async fn n_csr_cre_9500_a_member_under_a_term_redefining_its_core_term_is_read_as_its_expansion() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let probe_type = namespace.entity_type("RedefinedTermProbe")?;
    let registration = |id: &RegistrationId| -> Result<CSourceRegistration<Input>> {
        Ok(CSourceRegistration::builder(config.unreachable_origin().as_str())
            .id(id.clone())
            .information([RegistrationInfo::builder().entities([EntityInfo::new(probe_type.clone())]).build()?])
            .build()?)
    };
    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));

    let expiring_id = namespace.registration_id("expiring")?;
    let expiring = registration(&expiring_id)?;
    let set_term = under(&broker, r#"{"exp": {"@id": "https://uri.etsi.org/ngsi-ld/expiresAt", "@container": "@set"}}"#)?;
    // The model writes `expiresAt` under its core term only, so the member under the term is written as text.
    let expiry: RawJson = r#"["2099-01-01T00:00:00Z"]"#.parse()?;
    let document = UncheckedDocument::try_from(expiring.render())?.set_member("exp", &expiry);
    let request = set_term.unchecked(&RegisterContextSource { registration: &expiring })?.document(&document);
    expect_that!(&set_term.send_unchecked(request).await, answered(StatusCode::CREATED));
    let created = reading.registrations().retrieve(&expiring_id).send().await?;
    expect_that!(created.expires_at(), some(eq(&"2099-01-01T00:00:00Z".parse::<DateTime>()?)));
    broker.registrations().delete(&expiring_id).send().await?;

    let naming_id = namespace.registration_id("naming")?;
    let naming = registration(&naming_id)?;
    let plain_term = under(&broker, r#"{"props": "https://uri.etsi.org/ngsi-ld/propertyNames"}"#)?;
    // The model writes `propertyNames` under its core term only, so the `information` holding the term is written as
    // text.
    let information: RawJson = format!(r#"[{{"entities": [{{"type": "{probe_type}"}}], "props": ["speed"]}}]"#).parse()?;
    let document = UncheckedDocument::try_from(naming.render())?.set_member("information", &information);
    let request = plain_term.unchecked(&RegisterContextSource { registration: &naming })?.document(&document);
    expect_that!(
        &plain_term.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("'propertyNames'")
    );
    let unstored = reading.with_responses().registrations().retrieve(&naming_id).send().await;
    expect_that!(&unstored, answered(StatusCode::NOT_FOUND));
    Ok(())
}
