//! A value holding `@index` beside `@set` is bad request data.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
    value::object,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, ErrorType, NgsiLdMediaType, Value},
};

/// Pins: Create Entity with the Property p whose value is `{"@set": ["a", "b"], "@index": "i"}` answers 400
/// `BadRequestData` naming /p/value/@index, and the Entity is not created
/// Clause: 4.6.4, 5.5.4
/// Recorded: 4.6.4 asks for a value back as written and JSON-LD 1.1 expansion reads a set object as its values and
/// ignores its `@index` (section 9.7), so the index would vanish; Andromeda refuses it with `BadRequestData` naming
/// where it stands rather than store the values without it
#[gtest]
#[tokio::test]
async fn o_ent_cre_9552_a_value_holding_index_beside_set_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_id = namespace.urn("Shop", "indexed-set")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property(
            "p",
            object([("@set", Value::Array(vec![Value::from("a"), Value::from("b")])), ("@index", Value::from("i"))]),
        )
        .build()?;
    let answer = broker.with_responses().entities().create(&shop).send().await;
    expect_that!(
        &answer,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/p/value/@index")
    );
    let retrieved = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await;
    expect_that!(&retrieved, answered(StatusCode::NOT_FOUND));
    Ok(())
}
