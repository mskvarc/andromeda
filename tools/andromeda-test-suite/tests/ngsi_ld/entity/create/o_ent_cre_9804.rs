//! An Entity whose only attribute the request's @context maps to null is created as one written with no attribute.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    namespace::Namespace,
    null_mapped_names::{NullMappingClients, dropped_names_held},
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
};

/// Pins: Create Entity under a body @context mapping dropped to null, whose only attribute is dropped 1, answers 201
/// as Create Entity of an Entity of the same type with no attribute does, and Retrieve Entity answers the Entity with
/// no attribute
/// Clause: 5.6.1.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_ent_cre_9804_an_entity_whose_only_attribute_the_context_maps_to_null_is_created_bare() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let shop_type = namespace.entity_type("Shop")?;
    let only_dropped_id = namespace.urn("Shop", "only-dropped")?;
    let bare_id = namespace.urn("Shop", "bare")?;
    let only_dropped = Entity::builder()
        .id(only_dropped_id.clone())
        .entity_type(shop_type.clone())
        .property("dropped", 1)
        .build()?;
    let bare = Entity::builder().id(bare_id).entity_type(shop_type).build()?;
    let answer = clients.writer.with_responses().entities().create(&only_dropped).send().await;
    let bare_answer = clients.writer.with_responses().entities().create(&bare).send().await;
    expect_that!(&bare_answer, answered(StatusCode::CREATED));
    expect_that!(answer.answered_status(), eq(bare_answer.answered_status()));
    let retrieved = clients
        .linked
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&only_dropped_id)
        .send()
        .await?;
    expect_that!(retrieved.body().attributes.len(), eq(0));
    expect_that!(dropped_names_held(retrieved.body()), len(eq(0)));
    Ok(())
}
