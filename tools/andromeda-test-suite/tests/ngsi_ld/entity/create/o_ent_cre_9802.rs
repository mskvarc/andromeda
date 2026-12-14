//! An attribute whose name the request's @context maps to null is dropped by Create Entity.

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
    model::{Entity, NgsiLdMediaType},
};

/// Pins: Create Entity under a body @context mapping dropped to null and nulled to a null `@id`, with the Properties
/// dropped 1, nulled 2 and kept 3, answers 201, and Retrieve Entity under the same @context answers kept 3 and neither
/// dropped nor nulled under any name
/// Clause: 5.6.1.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_ent_cre_9802_an_attribute_the_context_maps_to_null_is_dropped() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let shop_id = namespace.urn("Shop", "null-mapped")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("dropped", 1)
        .property("nulled", 2)
        .property("kept", 3)
        .build()?;
    clients.writer.entities().create(&shop).send().await?.done()?;
    let retrieved = clients
        .linked
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("kept", property().value(3)));
    expect_that!(dropped_names_held(retrieved.body()), len(eq(0)));
    Ok(())
}
