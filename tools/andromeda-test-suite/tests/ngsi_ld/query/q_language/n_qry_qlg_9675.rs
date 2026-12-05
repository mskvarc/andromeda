//! A count reads a structured value written into an Attribute that held only Strings.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{AttributeName, Entity, EntityFragment, EntityTypeName, NgsiLdMediaType, Value},
    query::q,
};

/// The total Query Entities answers over the Gauges of `gauge_type` with q `status=="parked"|status=="idle"`, limit
/// 1, offset 10 and count true.
async fn counted(broker: &BrokerClient, gauge_type: &EntityTypeName, status: &AttributeName) -> Result<Option<u64>> {
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(gauge_type)
        .q(q::attr(status).eq("parked").or(q::attr(status).eq("idle")))
        .limit(1)
        .offset(10)
        .count(ResultsCount::Include)
        .send()
        .await?;
    Ok(page.total())
}

/// Pins: over three Gauges whose `status` is the String "parked", "moving" and "service", Query Entities with q
/// status=="parked"|status=="idle", limit 1, offset 10 and count true answers the total 1; after Update Attributes sets
/// the third Gauge's `status` to the array `["service", "parked"]` it answers 2, and after Update Attributes sets the
/// first Gauge's `status` to "moving" it answers 1
/// Clause: 4.9, 5.6.2, 5.7.2, 6.3.13
///
/// Clause 4.9 makes an equality hold where the Query Term value "Is included in the target value, if the latter is an
/// array", so the array holding "parked" matches beside the String "parked". The offset passes every match, so the
/// page is empty and the total is counted over the whole selection rather than read off the page's rows.
#[gtest]
#[tokio::test]
async fn n_qry_qlg_9675_a_count_reads_a_structured_value_written_into_an_attribute_that_held_only_strings() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let gauge_type = namespace.entity_type("Gauge")?;
    let status = namespace.attribute("status")?;
    let first_id = namespace.urn("Gauge", "first")?;
    let second_id = namespace.urn("Gauge", "second")?;
    let third_id = namespace.urn("Gauge", "third")?;
    for (id, value) in [(&first_id, "parked"), (&second_id, "moving"), (&third_id, "service")] {
        let gauge = Entity::builder()
            .id(id.clone())
            .entity_type(gauge_type.clone())
            .property(status.clone(), Value::from(value))
            .build()?;
        broker.entities().create(&gauge).send().await?.done()?;
    }
    expect_that!(counted(&broker, &gauge_type, &status).await?, some(eq(1)));
    let listed = EntityFragment::builder()
        .property(status.clone(), Value::Array(vec![Value::from("service"), Value::from("parked")]))
        .build()?;
    broker.entities().update_attributes(&third_id, &listed).send().await?.done()?;
    expect_that!(counted(&broker, &gauge_type, &status).await?, some(eq(2)));
    let moving = EntityFragment::builder().property(status.clone(), Value::from("moving")).build()?;
    broker.entities().update_attributes(&first_id, &moving).send().await?.done()?;
    expect_that!(counted(&broker, &gauge_type, &status).await?, some(eq(1)));
    Ok(())
}
