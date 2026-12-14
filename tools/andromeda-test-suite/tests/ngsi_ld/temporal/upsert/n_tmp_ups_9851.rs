//! A temporal evolution writing a literal whose own datatype and value type give two data types is bad request data.

use andromeda_test_suite::{broker, namespace::Namespace, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{Datatype, ErrorType, Property, TypedValue, Value, VocabTerm, evolution::TemporalEntity};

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

/// Pins: Create or Update Temporal Evolution of an Entity answers 400 `BadRequestData` for each of the six conflicting
/// pairs of Create Entity, as an attribute instance and as a sub-attribute of one
/// Clause: 4.5.2, 5.6.11
#[gtest]
#[tokio::test]
async fn n_tmp_ups_9851_a_temporal_evolution_writing_a_literal_of_two_data_types_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let counter_type = namespace.entity_type("Counter")?;
    for (position, (text, datatype, value_type)) in CONFLICTING.into_iter().enumerate() {
        let declared = Property::builder(typed(datatype, text)?)
            .value_type(value_type.parse()?)
            .observed_at("2024-01-02T00:00:00Z".parse()?)
            .build()?;
        let on_attribute = TemporalEntity::builder()
            .id(namespace.urn("Counter", format!("attribute-{position}"))?)
            .entity_type(counter_type.clone())
            .property("count", declared.clone())
            .build()?;
        let answer = broker.with_responses().temporal().create_or_update(&on_attribute).send().await;
        expect_that!(
            &answer,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData),
            "{text} {datatype} {value_type}"
        );
        let on_sub_attribute = TemporalEntity::builder()
            .id(namespace.urn("Counter", format!("sub-attribute-{position}"))?)
            .entity_type(counter_type.clone())
            .property(
                "reading",
                Property::builder(1).observed_at("2024-01-02T00:00:00Z".parse()?).property("count", declared),
            )
            .build()?;
        let answer = broker.with_responses().temporal().create_or_update(&on_sub_attribute).send().await;
        expect_that!(
            &answer,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData),
            "{text} {datatype} {value_type}"
        );
    }
    Ok(())
}
