//! A refresh rate reads back normalized.

use andromeda_test_suite::{broker, cleanup::Cleanup, config::SuiteConfig, namespace::Namespace, problem::answered};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::RegisterContextSource},
    model::{Duration, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, EntityInfo, RegistrationId, RegistrationInfo},
};

/// Pins: Register Context Source with a `refreshRate` of P16777217D, PT1.234567S, P2W, PT90M and PT0,5S each answers
/// 201, and Retrieve Context Source Registration answers P16777217D, PT1.234567S, P14D, PT1H30M and PT0.5S
/// Clause: Table 5.2.9-1, 4.5.19.1, 5.9.2.4, 5.5.4
/// Recorded: Andromeda reading, not v1.9.1: a duration is held as months, days and microseconds and written back from
/// them, a week as seven days, minutes beyond an hour as hours and minutes, and a decimal comma as a full stop; the
/// clause sets no spelling for a duration the broker answers with
#[gtest]
#[tokio::test]
async fn n_csr_cre_9015_a_refresh_rate_reads_back_normalized() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let building_type = namespace.entity_type("Building")?;
    let typed = [
        ("P16777217D", "P16777217D"),
        ("PT1.234567S", "PT1.234567S"),
        ("P2W", "P14D"),
        ("PT90M", "PT1H30M"),
    ];
    let ids = (1..=typed.len() + 1)
        .map(|n| -> Result<RegistrationId> { Ok(namespace.registration_id(n)?) })
        .collect::<Result<Vec<_>>>()?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _cleanup = ids.iter().fold(Cleanup::of(&broker), Cleanup::registration);
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for ((written, normalized), registration_id) in typed.into_iter().zip(&ids) {
        let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([EntityInfo::new(building_type.clone())]).build()?])
            .refresh_rate(written.parse::<Duration>()?)
            .build()?;
        broker.registrations().register(&registration).send().await?;
        let retrieved = json.registrations().retrieve(registration_id).send().await?;
        expect_that!(retrieved.refresh_rate().map(ToString::to_string), some(eq(normalized)), "{written}");
    }
    let comma_id = ids.last().or_fail()?;
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(comma_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(building_type.clone())]).build()?])
        .build()?;
    // The model writes a decimal comma as a full stop, so `refreshRate` is written as text.
    let refresh_rate: RawJson = r#""PT0,5S""#.parse()?;
    let document = UncheckedDocument::try_from(registration.render())?.set_member("refreshRate", &refresh_rate);
    let request = broker
        .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
        .document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let retrieved = json.registrations().retrieve(comma_id).send().await?;
    expect_that!(retrieved.refresh_rate().map(ToString::to_string), some(eq("PT0.5S")));
    Ok(())
}
