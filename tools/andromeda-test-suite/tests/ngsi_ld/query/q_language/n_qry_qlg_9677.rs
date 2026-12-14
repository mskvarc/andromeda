//! A literal's own datatype decides its data type beside an unrecognised value type.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Datatype, DateTime, Entity, NgsiLdMediaType, Property, TypedValue, Value, VocabTerm},
    query::q,
};

/// The value `text` typed as `datatype`.
fn typed(datatype: &str, text: &str) -> Result<Value> {
    Ok(Value::Typed(TypedValue::try_new(Datatype::from(datatype.parse::<VocabTerm>()?), text)?))
}

/// Pins: over a Counter holding count "4" typed xsd:integer beside `valueType` Count and testedAt
/// "2024-01-01T00:00:00Z" typed `DateTime` beside `valueType` Timestamp, Query Entities answers it for q count==4 and
/// for q testedAt==2024-01-01T00:00:00Z, and answers nothing for q count=="4"
/// Clause: 4.5.2, 4.9, 5.7.2
/// Recorded: RDF 1.1 Concepts section 3.3 makes the datatype IRI part of the literal, so "4" typed xsd:integer is a
/// number, and a `valueType` the broker does not recognise contradicts no literal
#[gtest]
#[tokio::test]
async fn n_qry_qlg_9677_a_literal_own_datatype_decides_its_data_type_beside_an_unrecognised_value_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let counter_type = namespace.entity_type("Counter")?;
    let counter_id = namespace.urn("Counter", "own-datatype")?;
    let counter = Entity::builder()
        .id(counter_id.clone())
        .entity_type(counter_type.clone())
        .property(
            "count",
            Property::builder(typed("http://www.w3.org/2001/XMLSchema#integer", "4")?).value_type("Count".parse()?),
        )
        .property(
            "testedAt",
            Property::builder(typed("DateTime", "2024-01-01T00:00:00Z")?).value_type("Timestamp".parse()?),
        )
        .build()?;
    broker.entities().create(&counter).send().await?.done()?;
    let accept = Accept::new(NgsiLdMediaType::Json);
    let number = broker
        .with_accept(accept.clone())
        .entities()
        .query()
        .entity_type(&counter_type)
        .q(q::attr("count").eq(4).build()?)
        .send()
        .await?;
    expect_that!(number.items(), elements_are![has_id(&counter_id)]);
    let instant = broker
        .with_accept(accept.clone())
        .entities()
        .query()
        .entity_type(&counter_type)
        .q(q::attr("testedAt").eq("2024-01-01T00:00:00Z".parse::<DateTime>()?).build()?)
        .send()
        .await?;
    expect_that!(instant.items(), elements_are![has_id(&counter_id)]);
    let text = broker
        .with_accept(accept)
        .entities()
        .query()
        .entity_type(&counter_type)
        .q(q::attr("count").eq("4").build()?)
        .send()
        .await?;
    expect_that!(text.items(), len(eq(0)));
    Ok(())
}
