//! A compact IRI whose prefix the request's @context maps to null names the absolute IRI it spells.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    core_context::under_inline_context,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
};

/// Pins: Create Entity under a body @context mapping ex to null, with the Property ex:a 1, answers 201, and Retrieve
/// Entity answers ex:a 1
/// Clause: 4.6.2, 5.5.7, JSON-LD 1.1 API section 5.2.2 (IRI Expansion step 6)
#[gtest]
#[tokio::test]
async fn o_ent_cre_9805_a_compact_iri_whose_prefix_the_context_maps_to_null_is_an_absolute_iri() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let writer = under_inline_context(&broker, r#"{"ex": null}"#)?;
    let shop_id = namespace.urn("Shop", "null-prefix")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("ex:a", 1)
        .build()?;
    writer.entities().create(&shop).send().await?.done()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("ex:a", property().value(1)));
    Ok(())
}
