//! A sub-attribute holding a typed structured value is written by Create Entity and by Batch Entity Creation.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, outcome::Done, value::object, vehicle_fleet::create_current};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Property, Value},
};

/// Pins: an Entity whose `address` Property has the sub-attribute `postal` holding the structured value `{"type":
/// "PostalAddress", "streetAddress": "Main 1"}` is created by Create Entity and another by Batch Entity Creation, and
/// Query Entities by their type answers both
/// Clause: 4.5.2, 5.6.1, 5.6.7, 5.7.2
///
/// A structured value is stored as its expanded node object, whose `@type` is an array of type IRIs.
#[gtest]
#[tokio::test]
async fn n_ent_cre_9750_a_sub_attribute_holding_a_typed_structured_value_is_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let site_type = namespace.entity_type("Site")?;
    let created_id = namespace.urn("Site", "created")?;
    let batched_id = namespace.urn("Site", "batched")?;
    let site = |id| -> Result<Entity<_>> {
        let postal = object([("type", Value::from("PostalAddress")), ("streetAddress", Value::from("Main 1"))]);
        Ok(Entity::builder()
            .id(id)
            .entity_type(site_type.clone())
            .property("address", Property::builder("x").property("postal", postal))
            .build()?)
    };
    broker.entities().create(&site(created_id.clone())?).send().await?.done()?;
    create_current(broker.entities(), &[site(batched_id.clone())?]).await?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let sites = json.entities().query().entity_type(&site_type).send().await?;
    expect_that!(sites.items(), unordered_elements_are![has_id(&created_id), has_id(&batched_id)]);
    Ok(())
}
