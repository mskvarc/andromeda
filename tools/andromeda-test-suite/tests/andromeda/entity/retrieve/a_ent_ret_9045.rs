//! An Entity's attributes and instances read back in written order after removals and insertions.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    entity_matcher::{has_attribute, has_instances},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::InstanceSelection},
    model::{Attribute, AttributeName, DatasetId, Entity, EntityFragment, NgsiLdMediaType, Property},
};

/// Pins: an Entity created with `a` (its default instance, then `urn:ds:1` and `urn:ds:2`), `b` and `c`; after Delete
/// Attribute of `a`'s `urn:ds:1`, Append Attributes of `a` with `urn:ds:3`, Delete Attribute of `b`, Append Attributes
/// of `d` and Partial Attribute Update of `a`'s `urn:ds:2` to 30, Retrieve Entity answers the attributes `a`, `c` and
/// `d` in that order, and `a`'s instances as its default instance, `urn:ds:2` holding 30 and `urn:ds:3`, in that order
/// Clause: 5.6.3, 5.6.4, 5.6.5, 5.7.1
/// Recorded: Andromeda implementation, not v1.9.1: an Entity's attributes, and each attribute's instances, read back
/// in the order they were written, a new instance after the others of its attribute and a new attribute after every
/// other, whatever removals came before
#[gtest]
#[tokio::test]
async fn a_ent_ret_9045_attributes_and_instances_read_back_in_written_order_after_removals_and_insertions() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sensor_id = namespace.urn("Sensor", 1)?;
    let (first, second, third) = (
        namespace.dataset_id("Dataset", 1)?,
        namespace.dataset_id("Dataset", 2)?,
        namespace.dataset_id("Dataset", 3)?,
    );
    let sensor = Entity::builder()
        .id(sensor_id.clone())
        .entity_type(namespace.entity_type("Sensor")?)
        .property("a", 1)
        .property("a", Property::builder(2).dataset_id(first.clone()))
        .property("a", Property::builder(3).dataset_id(second.clone()))
        .property("b", 4)
        .property("c", 5)
        .build()?;
    broker.entities().create(&sensor).send().await?.done()?;
    let a = "a".parse::<AttributeName>()?;
    broker
        .entities()
        .delete_attribute(&sensor_id, &a)
        .instances(InstanceSelection::Dataset(&first))
        .send()
        .await?
        .done()?;
    let appended = EntityFragment::builder()
        .property("a", Property::builder(6).dataset_id(third.clone()))
        .build()?;
    broker.entities().append_attributes(&sensor_id, &appended).send().await?.done()?;
    broker
        .entities()
        .delete_attribute(&sensor_id, &"b".parse::<AttributeName>()?)
        .send()
        .await?
        .done()?;
    let appended_2 = EntityFragment::builder().property("d", 7).build()?;
    broker.entities().append_attributes(&sensor_id, &appended_2).send().await?.done()?;
    let patch = Attribute::from(Property::builder(30).dataset_id(second.clone()).build()?).into_patch();
    broker.entities().update_attribute(&sensor_id, &a, patch).send().await?.done()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&sensor_id)
        .send()
        .await?;
    let entity = retrieved.body();
    let names: Vec<&str> = entity.attributes.names().map(AttributeName::as_str).collect();
    expect_that!(names, elements_are![eq(&"a"), eq(&"c"), eq(&"d")]);
    expect_that!(entity, has_instances("a", 3));
    let datasets: Vec<Option<DatasetId>> = entity
        .attributes
        .iter()
        .filter(|(name, _)| name.as_str() == "a")
        .flat_map(|(_, instances)| instances.iter().map(|instance| instance.meta().dataset_id.clone()))
        .collect();
    expect_that!(datasets, elements_are![none(), some(eq(&second)), some(eq(&third))]);
    verify_that!(entity, has_attribute("a", any_attribute().dataset_id(second).value(30)))
}
