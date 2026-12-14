//! A management cooldown or timeout with a fraction or an exponent reads back as its number.

use andromeda_test_suite::{broker, cleanup::Cleanup, config::SuiteConfig, namespace::Namespace};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{NgsiLdMediaType, Number},
    registration::{CSourceRegistration, RegistrationInfo, RegistrationManagementInfo},
};

/// Pins: Create Context Source Registration with a management cooldown and timeout of 250.25 and of 1e3
/// milliseconds answers 201, and Retrieve Context Source Registration answers each as the number written in its
/// canonical spelling, so 1e3 reads back as 1000
/// Clause: 4.6.4, 5.2.34, 5.9.2, 5.10.1
#[gtest]
#[tokio::test]
async fn n_csr_cre_9012_a_management_cooldown_or_timeout_with_a_fraction_or_an_exponent_reads_back_as_its_number() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let probe_type = namespace.entity_type("PeriodProbe")?;
    for (index, (written, read)) in [("250.25", "250.25"), ("1e3", "1000")].into_iter().enumerate() {
        let registration_id = namespace.registration_id(format!("period-{index}"))?;
        let period = written.parse::<Number>()?;
        let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([probe_type.as_str()]).build()?])
            .management(RegistrationManagementInfo::builder().cooldown(period.clone()).timeout(period).build()?)
            .build()?;
        let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
        broker.registrations().register(&registration).send().await?;
        let retrieved = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .registrations()
            .retrieve(&registration_id)
            .send()
            .await?;
        let management = retrieved.management().or_fail()?;
        expect_that!(management.cooldown().map(ToString::to_string), some(eq(read)), "cooldown {written}");
        expect_that!(management.timeout().map(ToString::to_string), some(eq(read)), "timeout {written}");
    }
    Ok(())
}
