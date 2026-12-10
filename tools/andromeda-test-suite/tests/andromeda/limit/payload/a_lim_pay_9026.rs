//! A subscription update whose geoq is over the budget is 413 and leaves the subscription unchanged.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    generated_payload::ring_polygon,
    namespace::Namespace,
    problem::{problem, problem_status, request_entity_too_large},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    query::geoquery,
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: Update Subscription with a `geoQ` Polygon one position over the budget answers 413
/// `RequestEntityTooLarge` naming the budget and `geoQ`, and the Subscription keeps the `geoQ` it held
/// Clause: 6.3.2, 5.8.2
/// Recorded: ETSI GS CIM 009 sets no size for an entity or a geometry; Andromeda budgets the JSON values of a
/// request (4,000,000), of an entity outside its geometries and JSON literals (1,000,000) and the positions of one
/// geometry (100,000), the stack running the defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9026_a_subscription_update_whose_geoq_is_over_the_budget_is_413_and_changes_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let budget = config.budget(Budget::Position)?;
    let probe_type = namespace.entity_type("Probe")?;
    let endpoint = config.unreachable_origin().join("notify")?;
    let subscription_id = namespace.subscription_id("geoq-update")?;
    let held = geoquery::intersects(ring_polygon(4)?).build()?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([probe_type.as_str()])
        .geo_q(held.clone())
        .notification(NotificationParams::builder(Endpoint::builder(endpoint).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let oversized = SubscriptionFragment::builder()
        .geo_q(geoquery::intersects(ring_polygon(budget + 1)?).build()?)
        .build()?;
    let refused = broker.with_responses().subscriptions().update(&subscription_id, &oversized).send().await;
    expect_that!(
        &refused,
        problem(StatusCode::PAYLOAD_TOO_LARGE, request_entity_too_large())
            .with_detail_containing(&budget.to_string())
            .with_detail_containing("geoQ")
    );
    expect_that!(problem_status(&refused), some(eq(413)));
    let stored = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .subscriptions()
        .retrieve(&subscription_id)
        .send()
        .await?;
    expect_that!(stored.geo_q(), some(eq(&held)));
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
