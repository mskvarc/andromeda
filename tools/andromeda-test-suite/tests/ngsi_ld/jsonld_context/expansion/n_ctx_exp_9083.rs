//! A relative node reference in a property value is kept as written under a body base.

use andromeda_test_suite::{
    attribute_matcher::property,
    base_identifiers::BaseIdentifiers,
    body_json::json_equals,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    value::object,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept, operation::QueryMethod},
    model::{Entity, NgsiLdMediaType, Property, Value},
};
use serde_json::json;

/// Pins: Create Entity under a body @context `[{"@base": <base>}, core]` whose Property `ref` holds the relative node
/// reference `{"id": "n1"}` answers 201, and Retrieve Entity under the core @context and Query Entities by POST under
/// the body @context answer `ref.value` as `{"id": "n1"}`
/// Clause: 4.6.4, 5.5.7
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9083_a_relative_node_reference_in_a_property_value_is_kept_as_written_under_a_body_base() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let referencing = Entity::builder()
        .id(ids.e1.clone())
        .entity_type(ids.entity_type.clone())
        .property("ref", Property::builder(object([("id", Value::from("n1"))])))
        .build()?;
    let body_context = broker.with_context(ids.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    body_context.entities().create(&referencing).send().await?.done()?;
    let retrieved = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&ids.e1)
        .send()
        .await?;
    expect_that!(retrieved.outcome.body(), has_attribute("ref", property().value_member(["id"], "n1")));
    expect_that!(&retrieved.body, json_equals("$.ref.value", json!({"id": "n1"})));
    let queried = body_context
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .method(QueryMethod::Post)
        .entity_type(&ids.entity_type)
        .ids(vec![ids.e1.clone()])
        .send()
        .await?;
    expect_that!(queried.outcome.items(), len(eq(1)));
    expect_that!(&queried.body, json_equals("$[0].ref.value", json!({"id": "n1"})));
    Ok(())
}
