//! A JSON literal is aggregated by the JSON it holds.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker::{self, BrokerClient},
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    value::json_literal,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        DateTime,
        EntityId,
        NgsiLdMediaType,
        Property,
        Value,
        evolution::{AggregatedTemporalEntity, AggregationMethod, TemporalEntity},
    },
    query::temporal_query,
};

/// The aggregation `methods` of `attribute` alone, over every instance written.
async fn aggregated(broker: &BrokerClient, id: &EntityId, attribute: &str, methods: Vec<AggregationMethod>) -> Result<AggregatedTemporalEntity> {
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve_aggregated(id)
        .temporal_q(temporal_query::after("2023-12-31T00:00:00Z".parse()?).aggregation_methods(methods))
        .attrs(vec![attribute.parse()?])
        .send()
        .await?;
    Ok(retrieved.body().clone())
}

/// Pins: over a Property observed as the JSON literals 5 and 7, `avg`, `sum`, `min` and `max` answer 6, 12, 5 and 7;
/// over one observed as the JSON literals `"pear"` and `"apple"`, `min` and `max` answer `"apple"` and `"pear"`; over
/// one observed as the JSON literals `true` and `false`, `avg` answers 0.5; and over one observed as the JSON literal 5
/// and then the plain number 7, `avg` and `sum` answer 6 and 12
/// Clause: Table 4.5.19.1-1, 4.5.19, 5.7.3.4, JSON-LD 1.1 section 4.2.2
///
/// Table 4.5.19.1-1 is defined on the JSON native data types, so a JSON literal takes the column of the JSON it holds,
/// and a literal and a plain value of one JSON type aggregate together.
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9046_a_json_literal_is_aggregated_by_the_json_it_holds() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let id = namespace.urn("AggregationSubject", "json-literal")?;
    let at = |hour: u32| format!("2024-01-01T0{hour}:00:00Z").parse::<DateTime>();
    let evolution = TemporalEntity::builder()
        .id(id.clone())
        .entity_type(namespace.entity_type("AggregationSubject")?)
        .property(
            namespace.attribute("level")?,
            Property::builder(json_literal(Value::from(5))).observed_at(at(0)?),
        )
        .property(
            namespace.attribute("level")?,
            Property::builder(json_literal(Value::from(7))).observed_at(at(1)?),
        )
        .property(
            namespace.attribute("label")?,
            Property::builder(json_literal(Value::from("pear"))).observed_at(at(0)?),
        )
        .property(
            namespace.attribute("label")?,
            Property::builder(json_literal(Value::from("apple"))).observed_at(at(1)?),
        )
        .property(
            namespace.attribute("flag")?,
            Property::builder(json_literal(Value::from(true))).observed_at(at(0)?),
        )
        .property(
            namespace.attribute("flag")?,
            Property::builder(json_literal(Value::from(false))).observed_at(at(1)?),
        )
        .property(
            namespace.attribute("mixed")?,
            Property::builder(json_literal(Value::from(5))).observed_at(at(0)?),
        )
        .property(namespace.attribute("mixed")?, Property::builder(7).observed_at(at(1)?))
        .build()?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    let level = format!("level_{namespace}");
    let numbers = aggregated(
        &broker,
        &id,
        &level,
        vec![AggregationMethod::Avg, AggregationMethod::Sum, AggregationMethod::Min, AggregationMethod::Max],
    )
    .await?;
    for (method, expected) in [
        (AggregationMethod::Avg, 6),
        (AggregationMethod::Sum, 12),
        (AggregationMethod::Min, 5),
        (AggregationMethod::Max, 7),
    ] {
        expect_that!(&numbers, has_aggregate(&level, method, all!(len(eq(1)), nth(0, period().value(expected)))));
    }
    let label = format!("label_{namespace}");
    let strings = aggregated(&broker, &id, &label, vec![AggregationMethod::Min, AggregationMethod::Max]).await?;
    expect_that!(
        &strings,
        has_aggregate(&label, AggregationMethod::Min, all!(len(eq(1)), nth(0, period().value("apple"))))
    );
    expect_that!(
        &strings,
        has_aggregate(&label, AggregationMethod::Max, all!(len(eq(1)), nth(0, period().value("pear"))))
    );
    let flag = format!("flag_{namespace}");
    let booleans = aggregated(&broker, &id, &flag, vec![AggregationMethod::Avg]).await?;
    let half = Value::Number("0.5".parse()?);
    expect_that!(
        &booleans,
        has_aggregate(&flag, AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(half))))
    );
    let mixed = format!("mixed_{namespace}");
    let together = aggregated(&broker, &id, &mixed, vec![AggregationMethod::Avg, AggregationMethod::Sum]).await?;
    expect_that!(
        &together,
        has_aggregate(&mixed, AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(6))))
    );
    expect_that!(
        &together,
        has_aggregate(&mixed, AggregationMethod::Sum, all!(len(eq(1)), nth(0, period().value(12))))
    );
    Ok(())
}
