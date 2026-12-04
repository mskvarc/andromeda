//! A partial update holding a JSON null inside a value is bad request data and leaves the value.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
    value::object,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::PartialAttributeUpdate},
    model::{Attribute, AttributeName, Change, Entity, ErrorType, Lossless, NgsiLdMediaType, Property, RawJson, Value},
};

/// Pins: Partial Attribute Update of the Property address with the value `{"street": null, "city": "y"}` over a held
/// address of `{"street": "a", "city": "x"}` answers 400 `BadRequestData` naming /address/value/street, and Retrieve
/// Entity answers address unchanged: JSON-LD expansion drops the null, so the value could not be stored as written
/// Clause: 4.5.0, 5.2.1, 5.5.4, 5.6.4.4
#[gtest]
#[tokio::test]
async fn n_att_pat_9550_a_partial_update_holding_a_json_null_in_a_value_is_bad_request_data_and_leaves_the_value() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_id = namespace.urn("Shop", "null-patched")?;
    let held = object([("street", Value::from("a")), ("city", Value::from("x"))]);
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("address", held.clone())
        .build()?;
    broker.entities().create(&shop).send().await?.done()?;
    let name: AttributeName = "address".parse()?;
    let patch = Attribute::from(Property::builder(object([("city", Value::from("y"))])).build()?).into_patch();
    // The model holds no JSON null, so the value is written as text.
    let value: RawJson = r#"{"street": null, "city": "y"}"#.parse()?;
    let document = UncheckedDocument::try_from(patch.render(Lossless::Normalized))?.set_member("value", &value);
    let change = Change::from(patch);
    let request = broker
        .unchecked(&PartialAttributeUpdate::builder().id(&shop_id).name(&name).attribute(&change).build())?
        .document(&document);
    let answer = broker.send_unchecked(request).await;
    expect_that!(
        &answer,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/address/value/street")
    );
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("address", property().value(held)));
    Ok(())
}
