//! A node reference in a property value is answered as written under a body prefix.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    body_json::json_equals,
    broker,
    core_context::under_inline_context,
    identifier_prefix::{GENERATED_INSTANCES, INSTANCE_PREFIX, PREFIX},
    namespace::Namespace,
    outcome::Done,
    value::object,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{Entity, NgsiLdMediaType, Property, Value},
};
use sonic_rs::json;

/// Pins: Query Entities by POST under a body @context defining the prefix `ex` for the base of every identifier and the
/// term `link` typed `@id`, over an Entity created under it whose Property `ref` holds the node reference
/// `{"id": <n1>}` and whose Property `data` holds `{"link": <n2>}`, answers 200 with `ref.value` as `{"id": <n1>}` and
/// `data.value` as `{"link": <n2>}`, byte for byte: implementations "shall preserve the representation of the content
/// of the values" and "return the original content" (clause 4.6.4)
/// Clause: 4.6.4, 5.2.5, 5.5.7
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9034_a_node_reference_in_a_property_value_is_answered_as_written_under_a_body_prefix() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let n2 = ids.under("n2")?;
    let definition = json!({
        (PREFIX): ids.base(),
        (INSTANCE_PREFIX): GENERATED_INSTANCES.as_str(),
        "link": {"@id": format!("https://test.andromeda/{namespace}/link"), "@type": "@id"}
    });
    let prefixed = under_inline_context(&broker, &definition.to_string())?;
    let referencing = Entity::builder()
        .id(ids.e1.clone())
        .entity_type(ids.entity_type.clone())
        .property("ref", Property::builder(object([("id", Value::from(ids.n1.as_str()))])))
        .property("data", Property::builder(object([("link", Value::from(n2.as_str()))])))
        .build()?;
    prefixed.entities().create(&referencing).send().await?.done()?;
    let received = prefixed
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
    expect_that!(&received.body, json_equals("$[0].ref.value", json!({"id": ids.n1.as_str()})));
    expect_that!(&received.body, json_equals("$[0].data.value", json!({"link": n2.as_str()})));
    Ok(())
}
