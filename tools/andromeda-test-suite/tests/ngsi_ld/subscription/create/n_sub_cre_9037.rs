//! An endpoint cooldown or timeout with a fraction or an exponent reads back as its number.

use andromeda_test_suite::{broker, config::SuiteConfig, namespace::Namespace};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{NgsiLdMediaType, Number},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: Create Subscription with a notification endpoint cooldown and timeout of 1.5, 1000.0, 1e3 and 0.001
/// milliseconds answers 201, and Retrieve Subscription answers each as the number written in its canonical spelling,
/// so 1000.0 and 1e3 read back as 1000
/// Clause: 4.6.4, Table 5.2.15-1, 5.8.1, 5.8.3
#[gtest]
#[tokio::test]
async fn n_sub_cre_9037_an_endpoint_cooldown_or_timeout_with_a_fraction_or_an_exponent_reads_back_as_its_number() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let unreachable = config.unreachable_origin().origin().ascii_serialization();
    let probe_type = namespace.entity_type("PeriodProbe")?;
    let periods = [("1.5", "1.5"), ("1000.0", "1000"), ("1e3", "1000"), ("0.001", "0.001")];
    for (index, (written, read)) in periods.into_iter().enumerate() {
        let subscription_id = namespace.subscription_id(format!("period-{index}"))?;
        let period = written.parse::<Number>()?;
        let endpoint = Endpoint::builder(format!("{unreachable}/notify"))
            .cooldown(period.clone())
            .timeout(period)
            .build()?;
        let subscription = Subscription::builder()
            .id(subscription_id.clone())
            .entities([probe_type.as_str()])
            .notification(NotificationParams::builder(endpoint).build()?)
            .build()?;
        broker.subscriptions().create(&subscription).send().await?;
        let stored = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .subscriptions()
            .retrieve(&subscription_id)
            .send()
            .await?;
        let endpoint = stored.notification().endpoint();
        expect_that!(endpoint.cooldown().map(ToString::to_string), some(eq(read)), "cooldown {written}");
        expect_that!(endpoint.timeout().map(ToString::to_string), some(eq(read)), "timeout {written}");
        broker.subscriptions().delete(&subscription_id).send().await?;
    }
    Ok(())
}
