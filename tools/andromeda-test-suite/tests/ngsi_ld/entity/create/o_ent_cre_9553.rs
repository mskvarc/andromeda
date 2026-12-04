//! A value holding keywords JSON-LD expansion keeps is admitted.

use andromeda_test_suite::{attribute_matcher::property, broker, entity_matcher::has_attribute, namespace::Namespace, outcome::Done, value::object};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Value},
};

/// Pins: Create Entity with the Property labels whose value is `{"languageMap": {"@none": "x", "en": "y"}}`, the
/// Property count whose value is `{"@value": 5}` and the Property tags whose value is `{"@set": ["a", "b"]}` answers
/// 201, and Retrieve Entity answers labels as written, count as 5 and tags as `["a", "b"]`
/// Clause: 4.6.4, 5.6.1
/// Recorded: Andromeda refuses a key JSON-LD 1.1 expansion drops from a value; `@none` keying a language map, a value
/// object and a set object are kept by expansion (sections 9.5, 9.7 and 9.16) and admitted
#[gtest]
#[tokio::test]
async fn o_ent_cre_9553_a_value_holding_keywords_expansion_keeps_is_admitted() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_id = namespace.urn("Shop", "kept")?;
    let labels = object([("languageMap", object([("@none", Value::from("x")), ("en", Value::from("y"))]))]);
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("labels", labels.clone())
        .property("count", object([("@value", Value::from(5))]))
        .property("tags", object([("@set", Value::Array(vec![Value::from("a"), Value::from("b")]))]))
        .build()?;
    broker.entities().create(&shop).send().await?.done()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    let entity = retrieved.body();
    expect_that!(entity, has_attribute("labels", property().value(labels)));
    expect_that!(entity, has_attribute("count", property().value(5)));
    expect_that!(
        entity,
        has_attribute("tags", property().value(Value::Array(vec![Value::from("a"), Value::from("b")])))
    );
    Ok(())
}
