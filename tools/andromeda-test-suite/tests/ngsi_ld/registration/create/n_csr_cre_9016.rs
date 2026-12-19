//! A refresh rate outside ISO 8601 or the broker's bounds is refused.

use andromeda_test_suite::{broker, config::SuiteConfig, namespace::Namespace, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{ErrorType, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: Register Context Source with a `refreshRate` of P1.5DT2H, PT.5S, PT5.S, P1DT, P1W2D, p1d, PT0.0000001S or
/// P2147483648D answers 400 `BadRequestData`, and no registration exists
/// Clause: Table 5.2.9-1, 4.5.19.1, 5.9.2.4, 5.5.4
/// Recorded: Andromeda bounds, not v1.9.1: a duration holds at most 2147483647 days and no part finer than a
/// microsecond, so PT0.0000001S and P2147483648D are refused; the six others are not of the form clause 4.5.19.1
/// writes
#[gtest]
#[tokio::test]
async fn n_csr_cre_9016_a_refresh_rate_outside_iso_8601_or_the_broker_bounds_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let building_type = namespace.entity_type("Building")?;
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    for (n, written) in ["P1.5DT2H", "PT.5S", "PT5.S", "P1DT", "P1W2D", "p1d", "PT0.0000001S", "P2147483648D"]
        .into_iter()
        .enumerate()
    {
        let registration_id = namespace.registration_id(n)?;
        let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([EntityInfo::new(building_type.clone())]).build()?])
            .build()?;
        // Some of the texts are no duration of the model, so `refreshRate` is written as text.
        let refresh_rate: RawJson = format!("\"{written}\"").parse()?;
        let document = UncheckedDocument::try_from(registration.render())?.set_member("refreshRate", &refresh_rate);
        let request = broker
            .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
            .document(&document);
        expect_that!(
            &broker.send_unchecked(request).await,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData),
            "{written}"
        );
        let retrieved = json.registrations().retrieve(&registration_id).send().await;
        expect_that!(&retrieved, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound), "{written}");
    }
    Ok(())
}
