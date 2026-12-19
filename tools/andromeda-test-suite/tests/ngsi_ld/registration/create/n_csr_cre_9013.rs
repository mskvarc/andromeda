//! A management cooldown or timeout of zero or below written with a fraction, or written as a string, is bad
//! request data.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    config::SuiteConfig,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{ErrorType, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, RegistrationInfo},
};

/// Pins: Create Context Source Registration with a management cooldown or timeout of 0.0, -0.5 or the string
/// "250.25" answers 400 `BadRequestData` and creates nothing
/// Clause: 5.2.34, 5.9.2.4
#[gtest]
#[tokio::test]
async fn n_csr_cre_9013_a_management_cooldown_or_timeout_of_zero_or_below_with_a_fraction_or_as_a_string_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let probe_type = namespace.entity_type("PeriodProbe")?;
    for member in ["cooldown", "timeout"] {
        for (index, value) in ["0.0", "-0.5", r#""250.25""#].into_iter().enumerate() {
            let registration_id = namespace.registration_id(format!("refused-{member}-{index}"))?;
            let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
                .id(registration_id.clone())
                .information([RegistrationInfo::builder().entities([probe_type.as_str()]).build()?])
                .build()?;
            // The model refuses the value, so `management` is written as text.
            let management: RawJson = format!(r#"{{"{member}": {value}}}"#).parse()?;
            let document = UncheckedDocument::try_from(registration.render())?.set_member("management", &management);
            let request = broker
                .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
                .document(&document);
            let answer = broker.send_unchecked(request).await;
            // A registration the broker wrongly creates is deleted when its case ends, so no forward to its endpoint
            // opens a cooldown a later test's registration naming the same endpoint would meet.
            let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
            expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData), "{member} {value}");
            let missing = broker
                .with_responses()
                .with_accept(Accept::new(NgsiLdMediaType::Json))
                .registrations()
                .retrieve(&registration_id)
                .send()
                .await;
            expect_that!(&missing, answered(StatusCode::NOT_FOUND), "{member} {value}");
        }
    }
    Ok(())
}
