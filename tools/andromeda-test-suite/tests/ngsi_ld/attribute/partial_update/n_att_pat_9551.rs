//! A partial update writing a literal whose own datatype and value type give two data types is bad request data.

use andromeda_test_suite::{attribute_matcher::property, broker, entity_matcher::has_attribute, namespace::Namespace, outcome::Done, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Attribute, AttributeName, Datatype, Entity, ErrorType, Lossless, NgsiLdMediaType, Property, TypedValue, Value, VocabTerm},
};

/// The value `text` typed as `datatype`.
fn typed(datatype: &str, text: &str) -> Result<Value> {
    Ok(Value::Typed(TypedValue::try_new(Datatype::from(datatype.parse::<VocabTerm>()?), text)?))
}

/// The six pairs of the literal's own datatype and a `valueType` that give it two data types.
const CONFLICTING: [(&str, &str, &str); 6] = [
    ("4", "http://www.w3.org/2001/XMLSchema#integer", "http://www.w3.org/2001/XMLSchema#string"),
    ("4", "http://www.w3.org/2001/XMLSchema#string", "http://www.w3.org/2001/XMLSchema#integer"),
    ("true", "http://www.w3.org/2001/XMLSchema#boolean", "http://www.w3.org/2001/XMLSchema#string"),
    ("2024-01-01T00:00:00Z", "http://www.w3.org/2001/XMLSchema#string", "DateTime"),
    ("2024-01-01T00:00:00Z", "DateTime", "http://www.w3.org/2001/XMLSchema#string"),
    ("2024-01-01", "Date", "DateTime"),
];

/// Pins: Partial Attribute Update of count with each of the six conflicting pairs of Create Entity, and of reading
/// with each as its sub-attribute, answers 400 `BadRequestData`, and Retrieve Entity answers count and reading
/// unchanged
/// Clause: 4.5.2, 5.6.4
#[gtest]
#[tokio::test]
async fn n_att_pat_9551_a_partial_update_writing_a_literal_of_two_data_types_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let counter_id = namespace.urn("Counter", "patched")?;
    let counter = Entity::builder()
        .id(counter_id.clone())
        .entity_type(namespace.entity_type("Counter")?)
        .property("count", 1)
        .property("reading", 2)
        .build()?;
    broker.entities().create(&counter).send().await?.done()?;
    for (text, datatype, value_type) in CONFLICTING {
        let declared = Property::builder(typed(datatype, text)?).value_type(value_type.parse()?).build()?;
        let patch = Attribute::from(declared.clone()).into_patch();
        let answer = broker
            .with_responses()
            .entities()
            .update_attribute(&counter_id, &"count".parse::<AttributeName>()?, patch)
            .form(Lossless::Concise)
            .send()
            .await;
        expect_that!(
            &answer,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData),
            "{text} {datatype} {value_type}"
        );
        let nested = Attribute::from(Property::builder(2).property("count", declared).build()?).into_patch();
        let answer = broker
            .with_responses()
            .entities()
            .update_attribute(&counter_id, &"reading".parse::<AttributeName>()?, nested)
            .form(Lossless::Concise)
            .send()
            .await;
        expect_that!(
            &answer,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData),
            "{text} {datatype} {value_type}"
        );
    }
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&counter_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("count", property().value(1)));
    expect_that!(retrieved.body(), has_attribute("reading", property().value(2)));
    Ok(())
}
