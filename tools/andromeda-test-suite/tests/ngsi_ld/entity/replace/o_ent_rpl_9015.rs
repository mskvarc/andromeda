//! Replace Entity drops an attribute whose name the request's @context maps to null.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::{has_attribute, lacks_attribute},
    namespace::Namespace,
    null_mapped_names::{NullMappingClients, dropped_names_held},
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
};

/// Pins: Replace Entity under a body @context mapping dropped to null, of an Entity holding other 0, with dropped 1
/// and kept 3, answers 204, and Retrieve Entity answers kept 3 alone
/// Clause: 5.6.18.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_ent_rpl_9015_replace_entity_drops_an_attribute_the_context_maps_to_null() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let shop_id = namespace.urn("Shop", "replaced")?;
    let shop_type = namespace.entity_type("Shop")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(shop_type.clone())
        .property("other", 0)
        .build()?;
    broker.entities().create(&shop).send().await?.done()?;
    let replacement = Entity::builder()
        .id(shop_id.clone())
        .entity_type(shop_type)
        .property("dropped", 1)
        .property("kept", 3)
        .build()?;
    clients.writer.entities().replace(&replacement).send().await?.done()?;
    let retrieved = clients
        .linked
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("kept", property().value(3)));
    expect_that!(retrieved.body(), lacks_attribute("other"));
    expect_that!(dropped_names_held(retrieved.body()), len(eq(0)));
    Ok(())
}
