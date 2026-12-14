//! A value type written beside a held literal of another data type is bad request data.

use andromeda_test_suite::{
    attribute_matcher::{any_attribute, property},
    attribute_member::Member,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::PartialAttributeUpdate},
    model::{Attribute, AttributeName, Change, Datatype, Entity, ErrorType, Lossless, NgsiLdMediaType, Property, TypedValue, Value, VocabTerm},
};

/// The value `text` typed as `datatype`.
fn typed(datatype: &str, text: &str) -> Result<Value> {
    Ok(Value::Typed(TypedValue::try_new(Datatype::from(datatype.parse::<VocabTerm>()?), text)?))
}

/// Pins: over count holding "4" typed xsd:integer, Partial Attribute Update whose Fragment holds only `valueType`
/// xsd:string answers 400 `BadRequestData`, and Retrieve Entity answers count holding "4" typed xsd:integer with no
/// `valueType`; the same Fragment naming xsd:decimal, which gives "4" its own data type, is applied
/// Clause: 4.5.2, 5.6.4
/// Recorded: the merge puts the `valueType` beside the held literal, which neither the Fragment nor the held
/// attribute shows alone
#[gtest]
#[tokio::test]
async fn n_att_pat_9552_a_value_type_written_beside_a_held_literal_of_another_data_type_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let counter_id = namespace.urn("Counter", "retyped")?;
    let held = typed("http://www.w3.org/2001/XMLSchema#integer", "4")?;
    let counter = Entity::builder()
        .id(counter_id.clone())
        .entity_type(namespace.entity_type("Counter")?)
        .property("count", held.clone())
        .build()?;
    broker.entities().create(&counter).send().await?.done()?;
    let name: AttributeName = "count".parse()?;
    for (value_type, outcome) in [
        ("http://www.w3.org/2001/XMLSchema#string", false),
        ("http://www.w3.org/2001/XMLSchema#decimal", true),
    ] {
        let patch = Attribute::from(Property::builder(4).value_type(value_type.parse()?).build()?).into_patch();
        let document = UncheckedDocument::try_from(patch.render(Lossless::Normalized))?.remove_member("value");
        let change = Change::from(patch);
        let request = broker
            .unchecked(&PartialAttributeUpdate::builder().id(&counter_id).name(&name).attribute(&change).build())?
            .document(&document);
        let answer = broker.send_unchecked(request).await;
        let retrieved = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&counter_id)
            .send()
            .await?;
        if outcome {
            expect_that!(&answer, ok(anything()), "{value_type}");
            expect_that!(
                retrieved.body(),
                has_attribute(
                    "count",
                    any_attribute()
                        .value_member_as_written([], held.clone())
                        .value_type(value_type.parse::<VocabTerm>()?)
                )
            );
        } else {
            expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData), "{value_type}");
            expect_that!(
                retrieved.body(),
                has_attribute("count", property().value_member_as_written([], held.clone()).without(Member::ValueType))
            );
        }
    }
    Ok(())
}
