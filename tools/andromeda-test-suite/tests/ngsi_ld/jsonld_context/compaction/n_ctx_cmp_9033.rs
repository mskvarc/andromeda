//! A name under a body prefix is compacted while the identifiers beside it are not.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    body_json::json_equals,
    broker,
    identifier_prefix::{prefixed, under_prefix},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{Entity, EntityTypeName, NgsiLdMediaType, Relationship, VocabProperty, VocabTerm},
};

/// Pins: Query Entities by POST under a body @context defining the prefix `ex` for a base, over an Entity whose type,
/// the name of its Property `<base>speed`, the `objectType` of its Relationship `owner` and the value of its
/// `VocabProperty` `category` lie under that base, and whose `id` and `owner.object` lie under it too, answers 200 with
/// the type as `ex:Vehicle`, the Property under the key `ex:speed`, the `objectType` as `ex:Vehicle` and the
/// `VocabProperty` value as `ex:Truck`, and with `id` and `owner.object` as the stored URIs, each byte for byte: names are
/// compacted to short terms (clause 5.5.7), identifiers are URIs (Tables 5.2.4-1 and 5.2.6-1)
/// Clause: 4.6.2, 5.2.4, 5.2.6, 5.2.35, 5.5.7
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9033_a_name_under_a_body_prefix_is_compacted_while_the_identifiers_beside_it_are_not() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let vehicle: EntityTypeName = format!("{}Vehicle", ids.base()).parse()?;
    let truck: VocabTerm = format!("{}Truck", ids.base()).parse()?;
    let entity = Entity::builder()
        .id(ids.e1.clone())
        .entity_type(vehicle.clone())
        .property(format!("{}speed", ids.base()).as_str(), 7)
        .relationship("owner", Relationship::builder(ids.e2.clone()).object_type(VocabTerm::from(&vehicle)))
        .vocab_property("category", VocabProperty::builder(truck))
        .build()?;
    broker.entities().create(&entity).send().await?.done()?;
    let received = under_prefix(&broker, ids.base())?
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .method(QueryMethod::Post)
        .entity_type(&vehicle)
        .ids(vec![ids.e1.clone()])
        .send()
        .await?;
    expect_that!(received.outcome.items(), len(eq(1)));
    let body = &received.body;
    expect_that!(body, json_equals("$[0].type", prefixed("Vehicle")));
    expect_that!(body, json_equals(&format!("$[0]['{}'].value", prefixed("speed")), 7));
    expect_that!(body, json_equals("$[0].owner.objectType", prefixed("Vehicle")));
    expect_that!(body, json_equals("$[0].category.vocab", prefixed("Truck")));
    expect_that!(body, json_equals("$[0].id", ids.e1.as_str()));
    expect_that!(body, json_equals("$[0].owner.object", ids.e2.as_str()));
    Ok(())
}
