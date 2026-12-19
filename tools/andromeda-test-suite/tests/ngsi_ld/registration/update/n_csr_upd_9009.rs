//! A patched refresh rate reads back normalized.

use andromeda_test_suite::{broker, cleanup::Cleanup, config::SuiteConfig, namespace::Namespace, problem::answered};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::UpdateRegistration},
    model::{Duration, NgsiLdMediaType, RawJson},
    registration::{CSourceRegistration, EntityInfo, RegistrationFragment, RegistrationInfo},
};

/// Pins: Update Context Source Registration replacing a `refreshRate` of PT1H with PT0,5M answers 204, and Retrieve
/// Context Source Registration answers PT30S
/// Clause: Table 5.2.9-1, 4.5.19.1, 5.9.3.4
/// Recorded: Andromeda reading, not v1.9.1: a duration is written back from the months, days and microseconds it is
/// held as, so half a minute is thirty seconds; the clause sets no spelling for a duration the broker answers with
#[gtest]
#[tokio::test]
async fn n_csr_upd_9009_a_patched_refresh_rate_reads_back_normalized() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let registration_id = namespace.registration_id(1)?;
    let building_type = namespace.entity_type("Building")?;
    // The registration is deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(building_type)]).build()?])
        .refresh_rate("PT1H".parse::<Duration>()?)
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let fragment = RegistrationFragment::builder().build()?;
    // The model writes a decimal comma as a full stop, so `refreshRate` is written as text.
    let refresh_rate: RawJson = r#""PT0,5M""#.parse()?;
    let document = UncheckedDocument::try_from(fragment.render())?
        .remove_member("type")
        .set_member("refreshRate", &refresh_rate);
    let request = broker
        .unchecked(&UpdateRegistration::builder().id(&registration_id).fragment(&fragment).build())?
        .document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT));
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    expect_that!(retrieved.refresh_rate().map(ToString::to_string), some(eq("PT30S")));
    Ok(())
}
