//! Stddev of strings answers no period.

use andromeda_test_suite::{aggregation_matcher::has_aggregate, broker, namespace::Namespace, outcome::Upserted};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        NgsiLdMediaType,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::temporal_query,
};

/// Pins: stddev over string instances, N/A for strings, answers an empty array
/// Clause: 4.5.0, 4.5.19, 4.5.19.1, 5.7.3.4
/// Recorded: Table 4.5.19.1-1 marks the method N/A for this value type and does not say how N/A is answered; a
/// method that obtains no value has none to write as the first member of a period, and 4.5.0 rules out null ("null cannot
/// be used as a value in NGSI-LD"), so Andromeda answers no period
#[gtest]
#[tokio::test]
async fn o_tmp_agg_0027_stddev_of_strings_answers_no_period() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let agg_id = namespace.urn("Agg", 1)?;
    let agg_type = namespace.entity_type("Agg")?;
    let agg_evolution = TemporalEntity::builder()
        .id(agg_id.clone())
        .entity_type(agg_type)
        .property("status", Property::builder("banana").observed_at("2024-01-01T00:00:00Z".parse()?))
        .property("status", Property::builder("apple").observed_at("2024-01-01T01:00:00Z".parse()?))
        .property("status", Property::builder("cherry").observed_at("2024-01-01T02:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&agg_evolution).send().await?.created()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve_aggregated(&agg_id)
        .selection(temporal_query::default_range().aggregation_methods([AggregationMethod::Stddev]))
        .send()
        .await?;
    expect_that!(retrieved.body(), has_aggregate("status", AggregationMethod::Stddev, len(eq(0))));
    Ok(())
}
