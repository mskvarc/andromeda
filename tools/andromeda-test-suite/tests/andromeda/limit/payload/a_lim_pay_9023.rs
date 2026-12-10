//! A query distance ordering reference geometry over the budget is too complex.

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
    query::ordering::{OrderBy, builders::EntityOrderingBuilder},
};

/// Pins: Query Entities through POST `/entityOperations/query` ordered by distance from a reference Polygon one
/// position over the budget answers 403 `TooComplexQuery` naming the budget
/// Clause: 5.5.6, 6.3.2, 5.2.43, 5.7.2
/// Recorded: ETSI GS CIM 009 sets no size for an entity or a geometry; Andromeda budgets the JSON values of a
/// request (4,000,000), of an entity outside its geometries and JSON literals (1,000,000) and the positions of one
/// geometry (100,000), the stack running the defaults
#[gtest]
#[tokio::test]
async fn a_lim_pay_9023_a_query_distance_ordering_reference_geometry_over_the_budget_is_too_complex() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let budget = SuiteConfig::get()?.budget(Budget::Position)?;
    let probe_type = namespace.entity_type("Probe")?;
    let refused = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .method(QueryMethod::Post)
        .entity_type(&probe_type)
        .ordering(EntityOrderingBuilder::from("location;dist-asc".parse::<OrderBy>()?).origin(ring_polygon(budget + 1)?))
        .send()
        .await;
    expect_that!(
        &refused,
        problem(StatusCode::FORBIDDEN, ErrorType::TooComplexQuery).with_detail_containing(&budget.to_string())
    );
    expect_that!(problem_status(&refused), some(eq(403)));
    Ok(())
}
