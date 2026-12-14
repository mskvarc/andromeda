//! A literal whose own datatype and value type give two data types is bad request data.

use andromeda_test_suite::{broker, namespace::Namespace, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Datatype, Entity, ErrorType, NgsiLdMediaType, Property, TypedValue, Value, VocabTerm},
};

/// The value `text` typed as `datatype`.
fn typed(datatype: &str, text: &str) -> Result<Value> {
    Ok(Value::Typed(TypedValue::try_new(Datatype::from(datatype.parse::<VocabTerm>()?), text)?))
}

/// The six pairs of the literal's own datatype and a `valueType` that give it two data types, each with a text both
/// admit.
const CONFLICTING: [(&str, &str, &str); 6] = [
    ("4", "http://www.w3.org/2001/XMLSchema#integer", "http://www.w3.org/2001/XMLSchema#string"),
    ("4", "http://www.w3.org/2001/XMLSchema#string", "http://www.w3.org/2001/XMLSchema#integer"),
    ("true", "http://www.w3.org/2001/XMLSchema#boolean", "http://www.w3.org/2001/XMLSchema#string"),
    ("2024-01-01T00:00:00Z", "http://www.w3.org/2001/XMLSchema#string", "DateTime"),
    ("2024-01-01T00:00:00Z", "DateTime", "http://www.w3.org/2001/XMLSchema#string"),
    ("2024-01-01", "Date", "DateTime"),
];

/// Pins: Create Entity answers 400 `BadRequestData` for "4" typed xsd:integer beside `valueType` xsd:string, "4"
/// typed xsd:string beside xsd:integer, "true" typed xsd:boolean beside xsd:string, "2024-01-01T00:00:00Z" typed
/// xsd:string beside `DateTime` and typed `DateTime` beside xsd:string, and "2024-01-01" typed `Date` beside
/// `DateTime`, each as an attribute and as a sub-attribute, and creates no Entity
/// Clause: 4.5.2, 4.9, 5.6.1
/// Recorded: clause 4.5.2 makes `valueType` the literal's datatype stated a second time and RDF 1.1 Concepts section
/// 3.3 gives a literal one datatype, so two recognised declarations giving two data types contradict each other
#[gtest]
#[tokio::test]
async fn n_ent_cre_9751_a_literal_whose_own_datatype_and_value_type_give_two_data_types_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let counter_type = namespace.entity_type("Counter")?;
    for (position, (text, datatype, value_type)) in CONFLICTING.into_iter().enumerate() {
        let declared = Property::builder(typed(datatype, text)?).value_type(value_type.parse()?).build()?;
        let on_attribute = Entity::builder()
            .id(namespace.urn("Counter", format!("attribute-{position}"))?)
            .entity_type(counter_type.clone())
            .property("count", declared.clone())
            .build()?;
        let answer = broker.with_responses().entities().create(&on_attribute).send().await;
        expect_that!(
            &answer,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData),
            "{text} {datatype} {value_type}"
        );
        let on_sub_attribute = Entity::builder()
            .id(namespace.urn("Counter", format!("sub-attribute-{position}"))?)
            .entity_type(counter_type.clone())
            .property("reading", Property::builder(1).property("count", declared))
            .build()?;
        let answer = broker.with_responses().entities().create(&on_sub_attribute).send().await;
        expect_that!(
            &answer,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData),
            "{text} {datatype} {value_type}"
        );
    }
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&counter_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(0)));
    Ok(())
}
