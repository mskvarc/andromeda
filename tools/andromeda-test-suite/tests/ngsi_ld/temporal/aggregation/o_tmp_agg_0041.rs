//! Numbers strings and relationships aggregate each by its own table.

use andromeda_test_suite::{
    aggregation_matcher::{aggregated_as, has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        NgsiLdMediaType,
        Property,
        Relationship,
        evolution::{AggregatedKind, AggregationMethod, TemporalEntity},
    },
    query::temporal_query,
};

/// Pins: avg, min, max, `totalCount` and `distinctCount` over a number, a string and a Relationship answer per
/// type: 150, 100, 200, 2, 2 for the number; no period, closed, open, 2, 2 for the string; no period for avg, min and
/// max and 2 and 2 for the Relationship, which stays a Relationship
/// Clause: 4.5.0, 4.5.19, 4.5.19.1, 5.7.3.4
/// Recorded: Tables 4.5.19.1-1 and 4.5.19.1-3 mark a method N/A for a value type and do not say how N/A is answered;
/// 4.5.0 rules out null, so Andromeda answers no period
#[gtest]
#[tokio::test]
async fn o_tmp_agg_0041_numbers_strings_and_relationships_aggregate_each_by_its_own_table() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let agg_id = namespace.urn("Agg", 1)?;
    let agg_type = namespace.entity_type("Agg")?;
    let agg_evolution = TemporalEntity::builder()
        .id(agg_id.clone())
        .entity_type(agg_type)
        .property("speed", Property::builder(100).observed_at("2024-01-01T00:00:00Z".parse()?))
        .property("speed", Property::builder(200).observed_at("2024-01-01T01:00:00Z".parse()?))
        .property("status", Property::builder("open").observed_at("2024-01-01T00:00:00Z".parse()?))
        .property("status", Property::builder("closed").observed_at("2024-01-01T01:00:00Z".parse()?))
        .relationship(
            "isParked",
            Relationship::builder(namespace.urn("Parking", "P1")?).observed_at("2024-01-01T00:00:00Z".parse()?),
        )
        .relationship(
            "isParked",
            Relationship::builder(namespace.urn("Parking", "P2")?).observed_at("2024-01-01T01:00:00Z".parse()?),
        )
        .build()?;
    broker.temporal().create_or_update(&agg_evolution).send().await?.created()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve_aggregated(&agg_id)
        .selection(temporal_query::default_range().aggregation_methods([
            AggregationMethod::Avg,
            AggregationMethod::Min,
            AggregationMethod::Max,
            AggregationMethod::TotalCount,
            AggregationMethod::DistinctCount,
        ]))
        .send()
        .await?;
    let aggregated = retrieved.body();
    for (method, expected) in [
        (AggregationMethod::Avg, 150),
        (AggregationMethod::Min, 100),
        (AggregationMethod::Max, 200),
        (AggregationMethod::TotalCount, 2),
        (AggregationMethod::DistinctCount, 2),
    ] {
        expect_that!(aggregated, has_aggregate("speed", method, all!(len(eq(1)), nth(0, period().value(expected)))));
    }
    expect_that!(aggregated, has_aggregate("status", AggregationMethod::Avg, len(eq(0))));
    for (method, expected) in [(AggregationMethod::Min, "closed"), (AggregationMethod::Max, "open")] {
        expect_that!(aggregated, has_aggregate("status", method, all!(len(eq(1)), nth(0, period().value(expected)))));
    }
    for method in [AggregationMethod::Avg, AggregationMethod::Min, AggregationMethod::Max] {
        expect_that!(aggregated, has_aggregate("isParked", method, len(eq(0))));
    }
    for method in [AggregationMethod::TotalCount, AggregationMethod::DistinctCount] {
        for attribute in ["status", "isParked"] {
            expect_that!(aggregated, has_aggregate(attribute, method, all!(len(eq(1)), nth(0, period().value(2)))));
        }
    }
    expect_that!(aggregated, aggregated_as("isParked", AggregatedKind::Relationship));
    Ok(())
}
