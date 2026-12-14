//! Append Attributes drops an attribute whose name the request's @context maps to null.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    null_mapped_names::{NullMappingClients, dropped_names_held},
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, NgsiLdMediaType},
};

/// Pins: Append Attributes under a body @context mapping dropped to null, with dropped 1 and kept 3, to an Entity
/// holding other 0, answers 204, and Retrieve Entity answers other 0 and kept 3 and no attribute dropped
/// Clause: 5.6.3.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_att_app_9019_append_attributes_drops_an_attribute_the_context_maps_to_null() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let shop_id = namespace.urn("Shop", "appended")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("other", 0)
        .build()?;
    broker.entities().create(&shop).send().await?.done()?;
    let fragment = EntityFragment::builder().property("dropped", 1).property("kept", 3).build()?;
    clients.writer.entities().append_attributes(&shop_id, &fragment).send().await?.done()?;
    let retrieved = clients
        .linked
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("other", property().value(0)));
    expect_that!(retrieved.body(), has_attribute("kept", property().value(3)));
    expect_that!(dropped_names_held(retrieved.body()), len(eq(0)));
    Ok(())
}
