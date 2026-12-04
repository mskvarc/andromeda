//! Linked entities under a body base carry the stored identifiers.

use andromeda_test_suite::{
    attribute_matcher::relationship,
    base_identifiers::BaseIdentifiers,
    body_json::{json_count, json_equals},
    broker,
    entity_matcher::has_attribute,
    identity_matcher::has_id,
    linked_entity::linked_entities,
    namespace::Namespace,
    nth::nth,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept, operation::QueryMethod},
    model::{Entity, NgsiLdMediaType, VocabTerm},
    query::Join,
};

/// Pins: Query Entities by POST under a body @context `[{"@base": <base>}, core]` over an Entity whose `parent` names a
/// second Entity of the same type answers 200 with `parent.object` and, with `join=inline` and `joinLevel=1`,
/// `parent.entity.id` as the stored URI, and with `join=flat` answers exactly the two Entities, each once under its stored `id`, each
/// byte for byte
/// Clause: 4.5.23, 5.5.7, 5.7.2.5
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9013_linked_entities_under_a_body_base_carry_stored_identifiers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let linking = ids.entity(&ids.e1, Some(VocabTerm::from(&ids.entity_type)))?;
    let linked = Entity::builder()
        .id(ids.e2.clone())
        .entity_type(ids.entity_type.clone())
        .property("speed", 5)
        .build()?;
    broker.entities().create(&linked).send().await?.done()?;
    broker.entities().create(&linking).send().await?.done()?;
    let body_context = broker
        .with_context(ids.body_context()?)?
        .with_context_delivery(ContextDelivery::LdJsonBody)
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json));
    let inline = body_context
        .entities()
        .query()
        .method(QueryMethod::Post)
        .entity_type(&ids.entity_type)
        .ids(vec![ids.e1.clone()])
        .join(Join::Inline)
        .join_level(1.try_into()?)
        .send()
        .await?;
    expect_that!(inline.outcome.items(), len(eq(1)));
    let entity = inline.outcome.items().first().or_fail()?;
    expect_that!(entity, has_attribute("parent", relationship().object(ids.e2.clone())));
    expect_that!(linked_entities(entity, &["parent"]), nth(0, has_id(&ids.e2)));
    expect_that!(&inline.body, json_equals("$[0].parent.object", ids.e2.as_str()));
    expect_that!(&inline.body, json_equals("$[0].parent.entity.id", ids.e2.as_str()));
    let flat = body_context
        .entities()
        .query()
        .method(QueryMethod::Post)
        .entity_type(&ids.entity_type)
        .ids(vec![ids.e1.clone()])
        .join(Join::Flat)
        .join_level(1.try_into()?)
        .send()
        .await?;
    expect_that!(flat.outcome.items(), len(eq(2)));
    expect_that!(flat.outcome.items(), contains(has_id(&ids.e1)));
    expect_that!(flat.outcome.items(), contains(has_id(&ids.e2)));
    expect_that!(&flat.body, json_count("$", 2));
    for id in [&ids.e1, &ids.e2] {
        expect_that!(&flat.body, json_equals(&format!("$[?@.id=='{}'].id", id.as_str()), id.as_str()));
    }
    Ok(())
}
