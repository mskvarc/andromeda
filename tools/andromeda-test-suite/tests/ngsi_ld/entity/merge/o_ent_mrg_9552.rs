//! Merge Entity removes nothing for a member whose name the request's @context maps to null.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    null_mapped_names::NullMappingClients,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, NgsiLdMediaType},
};

/// Pins: Merge Entity under a body @context mapping dropped to null, with dropped 7 and kept 3, of an Entity created
/// under the Core @context with dropped 1, answers 204, and Retrieve Entity under the Core @context answers dropped 1
/// and `https://example.org/kept` 3
/// Clause: 5.6.17.4, 5.5.12, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_ent_mrg_9552_merge_entity_leaves_the_attribute_a_null_mapped_term_would_name() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let shop_id = namespace.urn("Shop", "merged")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("dropped", 1)
        .build()?;
    broker.entities().create(&shop).send().await?.done()?;
    let fragment = EntityFragment::builder().property("dropped", 7).property("kept", 3).build()?;
    clients.writer.entities().merge(&shop_id, &fragment).send().await?.done()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("dropped", property().value(1)));
    expect_that!(retrieved.body(), has_attribute("https://example.org/kept", property().value(3)));
    Ok(())
}
