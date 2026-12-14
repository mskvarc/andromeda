//! An attribute whose name the request's @context maps to null is dropped where the JSON-LD processor expands the
//! Entity.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    core_context::under_inline_context,
    entity_matcher::has_attribute,
    namespace::Namespace,
    null_mapped_names::dropped_names_held,
    outcome::Done,
    value::object,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Value},
};

/// Pins: Create Entity under a body @context mapping dropped to null, kept to `https://example.org/kept` and nesting
/// to `@nest`, with dropped 1 beside kept `{"nesting": {"level": 1}}`, whose alias of `@nest` the typed expansion
/// leaves to the JSON-LD processor, answers 201, and Retrieve Entity answers kept and no attribute dropped
/// Clause: 5.6.1.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_ent_cre_9806_an_attribute_the_context_maps_to_null_is_dropped_by_the_processor_path() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let writer = under_inline_context(&broker, r#"{"dropped": null, "kept": "https://example.org/kept", "nesting": "@nest"}"#)?;
    let shop_id = namespace.urn("Shop", "nested")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("dropped", 1)
        .property("kept", object([("nesting", object([("level", Value::from(1))]))]))
        .build()?;
    writer.entities().create(&shop).send().await?.done()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("https://example.org/kept", property()));
    expect_that!(dropped_names_held(retrieved.body()), len(eq(0)));
    Ok(())
}
