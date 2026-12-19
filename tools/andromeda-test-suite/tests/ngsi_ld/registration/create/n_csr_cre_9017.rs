//! A cache duration reads back normalized.

use andromeda_test_suite::{broker, cleanup::Cleanup, config::SuiteConfig, namespace::Namespace, problem::answered};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{Duration, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo, RegistrationManagementInfo},
};

/// Pins: Register Context Source with a management `cacheDuration` of P16777217D and of PT0,5S each answers 201, and
/// Retrieve Context Source Registration answers P16777217D and PT0.5S
/// Clause: Table 5.2.34-1, 4.5.19.1, 5.9.2.4, 5.5.4
/// Recorded: Andromeda reading, not v1.9.1: a duration is written back from the months, days and microseconds it is
/// held as, a decimal comma as a full stop; the clause sets no spelling for a duration the broker answers with
#[gtest]
#[tokio::test]
async fn n_csr_cre_9017_a_cache_duration_reads_back_normalized() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let building_type = namespace.entity_type("Building")?;
    let days_id = namespace.registration_id("days")?;
    let comma_id = namespace.registration_id("comma")?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _cleanup = Cleanup::of(&broker).registration(&days_id).registration(&comma_id);
    let days = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(days_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(building_type.clone())]).build()?])
        .management(
            RegistrationManagementInfo::builder()
                .cache_duration("P16777217D".parse::<Duration>()?)
                .build()?,
        )
        .build()?;
    broker.registrations().register(&days).send().await?;
    let comma = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(comma_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(building_type.clone())]).build()?])
        .build()?;
    // The model writes a decimal comma as a full stop, so `management` is written as text.
    let management: RawJson = r#"{"cacheDuration": "PT0,5S"}"#.parse()?;
    let document = UncheckedDocument::try_from(comma.render())?.set_member("management", &management);
    let request = broker
        .unchecked(&RegisterContextSource::builder().registration(&comma).build())?
        .document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for (registration_id, normalized) in [(&days_id, "P16777217D"), (&comma_id, "PT0.5S")] {
        let retrieved = json.registrations().retrieve(registration_id).send().await?;
        expect_that!(
            retrieved
                .management()
                .and_then(RegistrationManagementInfo::cache_duration)
                .map(ToString::to_string),
            some(eq(normalized))
        );
    }
    Ok(())
}
