//! A count taken by walking the selection reads a JSON literal written into an Attribute that held none.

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

/// The total Query Entities answers over the Gauges of `gauge_type` with q `level>3` on `level`, limit 1 and count
/// true.
async fn counted(broker: &BrokerClient, gauge_type: &EntityTypeName, level: &AttributeName) -> Result<Option<u64>> {
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(gauge_type)
        .q(q::attr(level).gt(3))
        .limit(1)
        .count(ResultsCount::Include)
        .send()
        .await?;
    Ok(page.total())
}

/// Pins: over a Gauge whose `level` is the Number 5 and one whose `level` is the Number 2, Query Entities with q
/// level>3, limit 1 and count true answers the total 1; after Update Attributes sets the second Gauge's `level` to
/// the JSON literal 7 it answers 2, and after Update Attributes sets the first Gauge's `level` to the JSON literal 1
/// it answers 1
/// Clause: 4.9, 4.5.2, 5.6.2, 5.7.2, 6.3.13
///
/// The target value data type of a JSON literal is the type of the JSON it holds, so the literal 7 is above 3 and the
/// literal 1 is not, whether or not an instance of `level` held a literal before. The two Gauges are the whole
/// selection and one of them always holds a `level` above 3, so a walk of the first Entities of the selection fills
/// the page of one, and the total is counted by walking the selection rather than from the `level` index.
#[gtest]
#[tokio::test]
async fn n_qry_qlg_9673_a_walked_count_reads_a_json_literal_written_into_an_attribute_that_held_none() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let gauge_type = namespace.entity_type("Gauge")?;
    let level = namespace.attribute("level")?;
    let five_id = namespace.urn("Gauge", "five")?;
    let two_id = namespace.urn("Gauge", "two")?;
    for (id, value) in [(&five_id, 5), (&two_id, 2)] {
        let gauge = Entity::builder()
            .id(id.clone())
            .entity_type(gauge_type.clone())
            .property(level.clone(), Value::from(value))
            .build()?;
        broker.entities().create(&gauge).send().await?.done()?;
    }
    expect_that!(counted(&broker, &gauge_type, &level).await?, some(eq(1)));
    let seven = EntityFragment::builder().property(level.clone(), json_literal(Value::from(7))).build()?;
    broker.entities().update_attributes(&two_id, &seven).send().await?.done()?;
    expect_that!(counted(&broker, &gauge_type, &level).await?, some(eq(2)));
    let one = EntityFragment::builder().property(level.clone(), json_literal(Value::from(1))).build()?;
    broker.entities().update_attributes(&five_id, &one).send().await?.done()?;
    expect_that!(counted(&broker, &gauge_type, &level).await?, some(eq(1)));
    Ok(())
}
