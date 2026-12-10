//! A snapshot query reference geometry over the budget is too complex and stores nothing.

use andromeda_test_suite::{
    broker,
    budget::Budget,
    config::SuiteConfig,
    generated_payload::ring_polygon,
    namespace::Namespace,
    problem::{problem, problem_status},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{ErrorType, NgsiLdMediaType},
    query::geoquery,
    snapshot::{QueryDocument, Snapshot, SnapshotId},
};

/// Pins: Create Snapshot whose entity query carries a `geoQ` Polygon one position over the budget answers 403
/// `TooComplexQuery` naming the budget, and stores no Snapshot
/// Clause: 5.5.6, 6.3.2, 5.16.1
/// Recorded: ETSI GS CIM 009 sets no size for an entity or a geometry; Andromeda budgets the JSON values of a
/// request (4,000,000), of an entity outside its geometries and JSON literals (1,000,000) and the positions of one
/// geometry (100,000), the stack running the defaults; a reference geometry over the budget is recorded no further
/// than it, so no capture could resolve the query and none is stored
#[gtest]
#[tokio::test]
async fn a_lim_pay_9024_a_snapshot_query_reference_geometry_over_the_budget_is_too_complex_and_stores_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::Position)?;
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-geoq").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(
            QueryDocument::builder()
                .entities([namespace.entity_type("Probe")?.as_str()])
                .geo_q(geoquery::intersects(ring_polygon(budget + 1)?).build()?)
                .build()?,
        )
        .build()?;
    let refused = broker.with_responses().snapshots().create(&snapshot).send().await;
    expect_that!(
        &refused,
        problem(StatusCode::FORBIDDEN, ErrorType::TooComplexQuery).with_detail_containing(&budget.to_string())
    );
    expect_that!(problem_status(&refused), some(eq(403)));
    let absent = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .snapshots()
        .retrieve(&snapshot_id)
        .send()
        .await;
    expect_that!(&absent, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound));
    Ok(())
}
