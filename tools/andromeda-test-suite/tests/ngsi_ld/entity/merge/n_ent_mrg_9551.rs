//! A merge holding a JSON null inside a value is bad request data and leaves the value.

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
    http::{UncheckedDocument, headers::Accept, operation::MergeEntity},
    model::{Entity, EntityFragment, ErrorType, Lossless, NgsiLdMediaType, RawJson, Value},
};

/// Pins: Merge Entity with a fragment setting the Property address to `{"street": null, "city": "y"}` over a held
/// address of `{"street": "a", "city": "x"}` answers 400 `BadRequestData` naming /address/value/street, and Retrieve
/// Entity answers address unchanged: JSON-LD expansion drops the null, so the merge would neither remove nor set the
/// street; a removal is written as the NGSI-LD Null
/// Clause: 4.5.0, 5.2.1, 5.5.4, 5.5.12
#[gtest]
#[tokio::test]
async fn n_ent_mrg_9551_a_merge_holding_a_json_null_in_a_value_is_bad_request_data_and_leaves_the_value() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_id = namespace.urn("Shop", "null-merged")?;
    let held = object([("street", Value::from("a")), ("city", Value::from("x"))]);
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("address", held.clone())
        .build()?;
    broker.entities().create(&shop).send().await?.done()?;
    let fragment = EntityFragment::builder().build()?;
    // The model holds no JSON null, so `address` is written as text.
    let address: RawJson = r#"{"type": "Property", "value": {"street": null, "city": "y"}}"#.parse()?;
    let document = UncheckedDocument::try_from(fragment.render(Lossless::Normalized))?.set_member("address", &address);
    let request = broker
        .unchecked(&MergeEntity::builder().id(&shop_id).fragment(&fragment).build())?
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
