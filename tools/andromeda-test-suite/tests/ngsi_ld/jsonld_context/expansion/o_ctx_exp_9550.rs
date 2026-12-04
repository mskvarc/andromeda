//! A key or an attribute name the request's @context aliases to `@none` is bad request data.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
    value::object,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept},
    model::{Context, ContextEntry, Entity, ErrorType, InlineContext, NgsiLdMediaType, Value},
};

/// Pins: Create Entity under a body @context defining the term nada as an alias of `@none` answers 400
/// `BadRequestData` naming /p/value/nada for the Property p whose value is `{"nada": 1, "name": "y"}`, and naming
/// /nada for an attribute named nada; neither Entity is created
/// Clause: 4.6.4, 5.5.4, 5.5.7
/// Recorded: 4.6.4 asks for a value back as written; a term aliased to a keyword stands for it (JSON-LD 1.1 section
/// 4.1.6), and expansion drops `@none` from a node object with the member it carries; Andromeda refuses the key and
/// the attribute name with `BadRequestData` naming where they stand rather than store the entity without them
#[gtest]
#[tokio::test]
async fn o_ctx_exp_9550_a_key_or_an_attribute_name_aliased_to_none_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let writer = broker
        .with_context(Context::Single(ContextEntry::Inline(r#"{"nada": "@none"}"#.parse::<InlineContext>()?)))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let shop_type = namespace.entity_type("Shop")?;
    let in_value_id = namespace.urn("Shop", "alias-in-value")?;
    let in_value = Entity::builder()
        .id(in_value_id.clone())
        .entity_type(shop_type.clone())
        .property("p", object([("nada", Value::from(1)), ("name", Value::from("y"))]))
        .build()?;
    let answer = writer.with_responses().entities().create(&in_value).send().await;
    expect_that!(
        &answer,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/p/value/nada")
    );
    let as_name_id = namespace.urn("Shop", "alias-as-name")?;
    let as_name = Entity::builder().id(as_name_id.clone()).entity_type(shop_type).property("nada", 1).build()?;
    let answer_2 = writer.with_responses().entities().create(&as_name).send().await;
    expect_that!(
        &answer_2,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/nada")
    );
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    for id in [&in_value_id, &as_name_id] {
        let retrieved = json.entities().retrieve(id).send().await;
        expect_that!(&retrieved, answered(StatusCode::NOT_FOUND), "{id}");
    }
    Ok(())
}
