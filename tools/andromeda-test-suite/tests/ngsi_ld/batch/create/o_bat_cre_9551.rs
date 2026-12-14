//! Batch Entity Creation drops an attribute whose name the request's @context maps to null.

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

/// Pins: Batch Entity Creation under a body @context mapping dropped to null, of two Entities each with dropped 1 and kept
/// 3, answers 201 for both, and Retrieve Entity answers each with kept 3 and no attribute dropped
/// Clause: 5.6.7.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_bat_cre_9551_batch_creation_drops_an_attribute_the_context_maps_to_null() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let shop_type = namespace.entity_type("Shop")?;
    let shop_ids = [namespace.urn("Shop", "first")?, namespace.urn("Shop", "second")?];
    let mut entities = Vec::with_capacity(shop_ids.len());
    for shop_id in &shop_ids {
        entities.push(
            Entity::builder()
                .id(shop_id.clone())
                .entity_type(shop_type.clone())
                .property("dropped", 1)
                .property("kept", 3)
                .build()?,
        );
    }
    clients.writer.entities().batch_create(&entities).send().await?.done()?;
    let json = clients.linked.with_accept(Accept::new(NgsiLdMediaType::Json));
    for shop_id in &shop_ids {
        let retrieved = json.entities().retrieve(shop_id).send().await?;
        expect_that!(retrieved.body(), has_attribute("kept", property().value(3)), "{shop_id}");
        expect_that!(dropped_names_held(retrieved.body()), len(eq(0)), "{shop_id}");
    }
    Ok(())
}
