//! A count reads the JSON literals of each Attribute that holds one, beside an Attribute that holds none.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    namespace::Namespace,
    outcome::Done,
    value::json_literal,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{AttributeName, Entity, EntityFragment, EntityTypeName, NgsiLdMediaType, Value},
    query::q,
};

/// The total Query Entities answers over the Gauges of `gauge_type` with q `level>3|depth>3`, limit 1, offset 10 and
/// count true.
async fn counted(broker: &BrokerClient, gauge_type: &EntityTypeName, level: &AttributeName, depth: &AttributeName) -> Result<Option<u64>> {
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(gauge_type)
        .q(q::attr(level).gt(3).or(q::attr(depth).gt(3)))
        .limit(1)
        .offset(10)
        .count(ResultsCount::Include)
        .send()
        .await?;
    Ok(page.total())
}

/// Pins: over three Gauges, the first with `level` the Number 5 and `depth` the Number 1, the second with `level` the
/// Number 2 and `depth` the JSON literal 9, the third with `level` the Number 1 and `depth` the Number 2, Query
/// Entities with q level>3|depth>3, limit 1, offset 10 and count true answers the total 2; after Update Attributes sets
/// the third Gauge's `level` to the JSON literal 7 it answers 3, and after Update Attributes sets the second Gauge's
/// `depth` to the Number 1 it answers 2
/// Clause: 4.9, 4.5.2, 5.6.2, 5.7.2, 6.3.13
///
/// The target value data type of a JSON literal is the type of the JSON it holds, so the literal 9 and the literal 7
/// are above 3, whichever of the two Attributes holds a literal and whether the other holds one too. The three counts
/// read `depth` alone holding a literal, then both Attributes, then `level` alone. The offset passes every match, so
/// the page is empty and the total is counted over the whole selection rather than read off the page's rows.
#[gtest]
#[tokio::test]
async fn n_qry_qlg_9674_a_count_reads_the_json_literals_of_each_attribute_that_holds_one() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let gauge_type = namespace.entity_type("Gauge")?;
    let level = namespace.attribute("level")?;
    let depth = namespace.attribute("depth")?;
    let first_id = namespace.urn("Gauge", "first")?;
    let second_id = namespace.urn("Gauge", "second")?;
    let third_id = namespace.urn("Gauge", "third")?;
    for (id, level_value, depth_value) in [
        (&first_id, Value::from(5), Value::from(1)),
        (&second_id, Value::from(2), json_literal(Value::from(9))),
        (&third_id, Value::from(1), Value::from(2)),
    ] {
        let gauge = Entity::builder()
            .id(id.clone())
            .entity_type(gauge_type.clone())
            .property(level.clone(), level_value)
            .property(depth.clone(), depth_value)
            .build()?;
        broker.entities().create(&gauge).send().await?.done()?;
    }
    expect_that!(counted(&broker, &gauge_type, &level, &depth).await?, some(eq(2)));
    let seven = EntityFragment::builder().property(level.clone(), json_literal(Value::from(7))).build()?;
    broker.entities().update_attributes(&third_id, &seven).send().await?.done()?;
    expect_that!(counted(&broker, &gauge_type, &level, &depth).await?, some(eq(3)));
    let one = EntityFragment::builder().property(depth.clone(), Value::from(1)).build()?;
    broker.entities().update_attributes(&second_id, &one).send().await?.done()?;
    expect_that!(counted(&broker, &gauge_type, &level, &depth).await?, some(eq(2)));
    Ok(())
}
