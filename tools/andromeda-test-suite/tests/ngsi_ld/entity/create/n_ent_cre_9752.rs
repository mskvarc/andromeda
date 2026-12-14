//! A literal whose declarations give it one data type is created with both declarations.

use andromeda_test_suite::{attribute_matcher::any_attribute, broker, entity_matcher::has_attribute, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Datatype, Entity, NgsiLdMediaType, Property, TypedValue, Value, VocabTerm},
};

/// The value `text` typed as `datatype`.
fn typed(datatype: &str, text: &str) -> Result<Value> {
    Ok(Value::Typed(TypedValue::try_new(Datatype::from(datatype.parse::<VocabTerm>()?), text)?))
}

/// Pins: Create Entity creates "2024-01-01T00:00:00Z" typed `DateTime` beside `valueType` Timestamp, "4" typed
/// xsd:integer beside xsd:decimal and beside xsd:integer, "4" typed xsd:integer alone and the plain "4" beside
/// xsd:integer, and Retrieve Entity answers each with its own `type` and its `valueType`
/// Clause: 4.5.2, 5.6.1, 5.7.1, C.6
/// Recorded: Timestamp expands into the default vocabulary and names no datatype the broker recognises, which RDF 1.1
/// Concepts section 5.3 accepts, so it contradicts no literal
#[gtest]
#[tokio::test]
async fn n_ent_cre_9752_a_literal_whose_declarations_give_it_one_data_type_is_created_with_both() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let integer = "http://www.w3.org/2001/XMLSchema#integer";
    let tested_at = typed("DateTime", "2024-01-01T00:00:00Z")?;
    let count = typed(integer, "4")?;
    let counter_id = namespace.urn("Counter", "one-data-type")?;
    let counter = Entity::builder()
        .id(counter_id.clone())
        .entity_type(namespace.entity_type("Counter")?)
        .property("testedAt", Property::builder(tested_at.clone()).value_type("Timestamp".parse()?))
        .property(
            "decimalCount",
            Property::builder(count.clone()).value_type("http://www.w3.org/2001/XMLSchema#decimal".parse()?),
        )
        .property("integerCount", Property::builder(count.clone()).value_type(integer.parse()?))
        .property("typedCount", count.clone())
        .property("plainCount", Property::builder("4").value_type(integer.parse()?))
        .build()?;
    broker.entities().create(&counter).send().await?.done()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&counter_id)
        .send()
        .await?;
    let entity = retrieved.body();
    expect_that!(
        entity,
        has_attribute(
            "testedAt",
            any_attribute()
                .value_member_as_written([], tested_at)
                .value_type("Timestamp".parse::<VocabTerm>()?)
        )
    );
    expect_that!(
        entity,
        has_attribute(
            "decimalCount",
            any_attribute()
                .value_member_as_written([], count.clone())
                .value_type("http://www.w3.org/2001/XMLSchema#decimal".parse::<VocabTerm>()?)
        )
    );
    expect_that!(
        entity,
        has_attribute(
            "integerCount",
            any_attribute()
                .value_member_as_written([], count.clone())
                .value_type(integer.parse::<VocabTerm>()?)
        )
    );
    expect_that!(entity, has_attribute("typedCount", any_attribute().value_member_as_written([], count)));
    expect_that!(
        entity,
        has_attribute(
            "plainCount",
            any_attribute()
                .value_member_as_written([], Value::from("4"))
                .value_type(integer.parse::<VocabTerm>()?)
        )
    );
    Ok(())
}
