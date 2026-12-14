//! A declared number is served in the canonical spelling of its own datatype.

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

/// Pins: Create Entity of "0.0000001" typed xsd:decimal beside `valueType` xsd:double and of "0.0000001" typed
/// xsd:double beside xsd:decimal, and Retrieve Entity answers the first as "0.0000001" and the second as "1E-7", each
/// typed as written
/// Clause: 4.5.2, 5.6.1, 5.7.1
/// Recorded: XML Schema Definition Language 1.1 Part 2 section 3.3.3 gives xsd:decimal a lexical space without an
/// exponent, so its canonical form is plain decimal notation; an xsd:double is spelled as the broker spells a number
#[gtest]
#[tokio::test]
async fn n_ent_cre_9753_a_declared_number_is_served_in_the_canonical_spelling_of_its_own_datatype() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let (decimal, double) = ("http://www.w3.org/2001/XMLSchema#decimal", "http://www.w3.org/2001/XMLSchema#double");
    let ratio_id = namespace.urn("Ratio", "spelled")?;
    let ratio = Entity::builder()
        .id(ratio_id.clone())
        .entity_type(namespace.entity_type("Ratio")?)
        .property("plain", Property::builder(typed(decimal, "0.0000001")?).value_type(double.parse()?))
        .property("floating", Property::builder(typed(double, "0.0000001")?).value_type(decimal.parse()?))
        .build()?;
    broker.entities().create(&ratio).send().await?.done()?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&ratio_id)
        .send()
        .await?;
    let entity = retrieved.body();
    expect_that!(
        entity,
        has_attribute("plain", any_attribute().value_member_as_written([], typed(decimal, "0.0000001")?))
    );
    expect_that!(
        entity,
        has_attribute("floating", any_attribute().value_member_as_written([], typed(double, "1E-7")?))
    );
    Ok(())
}
