//! A value object whose `@language` is `"@none"` is bad request data.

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

/// Pins: Create Entity with the Property p whose value is `{"@value": "x", "@language": "@none"}` answers 400
/// `BadRequestData` naming /p/value/@language, and the Entity is not created
/// Clause: 4.6.4, 5.5.4, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.4.8)
/// Recorded: 4.6.4 asks for a value back as written; JSON-LD 1.1 expansion keeps the string `"@none"` as the
/// language of a value object, but the JSON-LD processor Andromeda runs drops it; Andromeda refuses the value with
/// `BadRequestData` naming the `@language` key rather than store the string without it
#[gtest]
#[tokio::test]
async fn o_ent_cre_9801_a_value_object_whose_language_is_none_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_id = namespace.urn("Shop", "none-language")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("p", object([("@value", Value::from("x")), ("@language", Value::from("@none"))]))
        .build()?;
    let answer = broker.with_responses().entities().create(&shop).send().await;
    expect_that!(
        &answer,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/p/value/@language")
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
