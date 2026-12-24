//! A q with alternatives over two Attributes keeps what meets the whole of it.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    split_answer::answered_instances,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        Property,
        Value,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::{q::Query, temporal_query},
};

/// Filters over a speed of 30 with accuracy 1, of 60 with accuracy 5 and of 90 without one, and a fuelLevel of 40 and
/// of 20, each with the speeds and the fuel levels it keeps.
const CASES: [(&str, &[i64], &[i64]); 10] = [
    ("speed>80|fuelLevel<10", &[90], &[20, 40]),
    ("speed>80|fuelLevel<30", &[30, 60, 90], &[20, 40]),
    ("speed>100|fuelLevel<30", &[30, 60, 90], &[20]),
    ("speed>80|speed<40|fuelLevel<10", &[30, 90], &[20, 40]),
    ("speed.accuracy>3|fuelLevel<10", &[60], &[20, 40]),
    ("speed==60|speed.accuracy==1|fuelLevel==1", &[30, 60], &[20, 40]),
    ("speed==60|speed|fuelLevel==1", &[30, 60, 90], &[20, 40]),
    ("(speed>80|fuelLevel<10);fuelLevel>30", &[90], &[40]),
    ("(speed>80;fuelLevel>30)|(speed<40;fuelLevel<30)", &[30, 90], &[20, 40]),
    ("((speed==60|fuelLevel==1);speed.accuracy)|(fuelLevel==20;speed==1)", &[60], &[20, 40]),
];

/// Pins: for each filter over a Vehicle's speeds and fuel levels, with `|` and `;` nested either way and with a
/// sub-Attribute, Query Temporal Evolution of Entities answers the instances for which the filter holds with their
/// Attribute reduced to them, and `totalCount` counts as many
/// Clause: 5.7.4.4, 4.9, 4.5.19.1
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9793_alternatives_over_two_attributes_keep_what_meets_the_whole_filter() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let speed = |value: i64, at: &str| -> Result<_> { Ok(Property::builder(value).observed_at(at.parse()?)) };
    let evolution = TemporalEntity::builder()
        .id(namespace.urn("Vehicle", 1)?)
        .entity_type(vehicle_type.clone())
        .property("speed", speed(30, "2026-11-06T08:01:00Z")?.property("accuracy", Property::builder(1)))
        .property("speed", speed(60, "2026-11-06T08:02:00Z")?.property("accuracy", Property::builder(5)))
        .property("speed", speed(90, "2026-11-06T08:03:00Z")?)
        .property("fuelLevel", Property::builder(40).observed_at("2026-11-06T08:01:00Z".parse()?))
        .property("fuelLevel", Property::builder(20).observed_at("2026-11-06T08:04:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;

    for (filter, speeds, fuel_levels) in CASES {
        let q: Query = filter.parse()?;
        let listed = broker
            .temporal()
            .query_values(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
            .entity_type(&vehicle_type)
            .q(q.clone())
            .send()
            .await?;
        let vehicle = listed.items().first().or_fail()?;
        for (attribute, kept) in [("speed", speeds), ("fuelLevel", fuel_levels)] {
            let mut answered: Vec<i64> = answered_instances(vehicle)
                .into_iter()
                .filter_map(|(name, _, value)| match value {
                    Some(Value::Number(number)) if name == attribute => number.as_i64(),
                    Some(_) | None => None,
                })
                .collect();
            answered.sort_unstable();
            expect_that!(answered, eq(kept), "{attribute} under {filter}");
        }
        let counted = broker
            .temporal()
            .query_aggregated(temporal_query::after("2026-11-06T00:00:00Z".parse()?).aggregation_methods([AggregationMethod::TotalCount]))
            .entity_type(&vehicle_type)
            .q(q)
            .send()
            .await?;
        let total = |kept: &[i64]| i64::try_from(kept.len());
        expect_that!(
            counted.items(),
            elements_are![all!(
                has_aggregate("speed", AggregationMethod::TotalCount, nth(0, period().value(total(speeds)?))),
                has_aggregate("fuelLevel", AggregationMethod::TotalCount, nth(0, period().value(total(fuel_levels)?)))
            )],
            "the counts under {filter}"
        );
    }
    Ok(())
}
