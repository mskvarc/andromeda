//! Update Attributes of a member the request's @context maps to null answers as Update Attributes of nothing.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    null_mapped_names::{NullMappingClients, dropped_names_held},
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, NgsiLdMediaType},
};

/// Pins: Update Attributes under a body @context mapping dropped to null, whose only member is dropped 7, answers the
/// status and the body Update Attributes of an empty fragment answers on the same Entity, and the Entity keeps kept 1
/// and gains no attribute dropped
/// Clause: 5.6.2.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_att_upd_9015_update_attributes_of_a_member_the_context_maps_to_null_answers_as_an_empty_update() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let shop_id = namespace.urn("Shop", "updated")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("kept", 1)
        .build()?;
    clients.writer.entities().create(&shop).send().await?.done()?;
    let only_dropped = EntityFragment::builder().property("dropped", 7).build()?;
    let empty_fragment = EntityFragment::builder().build()?;
    let dropped_answer = clients
        .writer
        .with_responses()
        .entities()
        .update_attributes(&shop_id, &only_dropped)
        .send()
        .await;
    let empty_answer = clients
        .writer
        .with_responses()
        .entities()
        .update_attributes(&shop_id, &empty_fragment)
        .send()
        .await;
    expect_that!(dropped_answer.answered_status(), eq(empty_answer.answered_status()));
    expect_that!(dropped_answer.answered_body(), eq(empty_answer.answered_body()));
    let retrieved = clients
        .linked
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("kept", property().value(1)));
    expect_that!(dropped_names_held(retrieved.body()), len(eq(0)));
    Ok(())
}
