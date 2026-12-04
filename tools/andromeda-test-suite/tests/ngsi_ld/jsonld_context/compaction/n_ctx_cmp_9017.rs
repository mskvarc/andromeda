//! A node reference in a property value is answered as written under a body base.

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

/// Pins: Query Entities by POST under a body @context `[{"@base": <base>}, core]` over an Entity whose Property `ref`
/// holds the node reference `{"id": <n1>}`, written under the core @context, answers 200 with `ref.value` as
/// `{"id": <n1>}`, byte for byte
/// Clause: 4.6.4, 5.5.7
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9017_a_node_reference_in_a_property_value_is_answered_as_written_under_a_body_base() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let referencing = Entity::builder()
        .id(ids.e1.clone())
        .entity_type(ids.entity_type.clone())
        .property("ref", Property::builder(object([("id", Value::from(ids.n1.as_str()))])))
        .build()?;
    broker.entities().create(&referencing).send().await?.done()?;
    let body_context = broker.with_context(ids.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    let received = body_context
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .method(QueryMethod::Post)
        .entity_type(&ids.entity_type)
        .ids(vec![ids.e1.clone()])
        .send()
        .await?;
    expect_that!(received.outcome.items(), len(eq(1)));
    let entity = received.outcome.items().first().or_fail()?;
    expect_that!(entity, has_attribute("ref", property().value_member(["id"], ids.n1.as_str())));
    expect_that!(&received.body, json_equals("$[0].ref.value", json!({"id": ids.n1.as_str()})));
    Ok(())
}
