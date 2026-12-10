//! A temporal query geoq reference geometry over the budget is too complex.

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
    http::{headers::Accept, operation::QueryMethod},
    model::{ErrorType, NgsiLdMediaType},
    query::{geoquery, temporal_query},
};

/// Pins: Query Temporal Evolution of Entities through POST `/temporal/entityOperations/query` with a `geoQ` reference
/// Polygon one position over the budget answers 403 `TooComplexQuery` naming the budget
/// Clause: 5.5.6, 6.3.2, 5.7.4
/// Recorded: ETSI GS CIM 009 sets no size for an entity or a geometry; Andromeda budgets the JSON values of a
/// request (4,000,000), of an entity outside its geometries and JSON literals (1,000,000) and the positions of one
/// geometry (100,000), the stack running the defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9025_a_temporal_query_geoq_reference_geometry_over_the_budget_is_too_complex() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::Position)?;
    let probe_type = namespace.entity_type("Probe")?;
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    let by_geo_q = json
        .temporal()
        .query(temporal_query::after("2024-01-01T00:00:00Z".parse()?))
        .method(QueryMethod::Post)
        .entity_type(&probe_type)
        .geo_q(geoquery::intersects(ring_polygon(budget + 1)?))
        .send()
        .await;
    expect_that!(
        &by_geo_q,
        problem(StatusCode::FORBIDDEN, ErrorType::TooComplexQuery).with_detail_containing(&budget.to_string())
    );
    expect_that!(problem_status(&by_geo_q), some(eq(403)));
    Ok(())
}
