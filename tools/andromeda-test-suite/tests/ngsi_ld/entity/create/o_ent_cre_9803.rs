//! An attribute or a sub-attribute whose name the request's @context maps to null is dropped unread.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    null_mapped_names::{NullMappingClients, dropped_names_held},
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{Entity, Lossless, NgsiLdMediaType, RawJson},
};

/// Pins: Create Entity under a body @context mapping dropped to null, whose attribute dropped is `{"type": "Bogus"}`
/// and whose Property kept 3 carries the sub-attribute dropped `{"type": "Property"}`, answers 201, and Retrieve
/// Entity answers kept 3 with no sub-attribute and no attribute dropped under any name
/// Clause: 5.6.1.4, 5.5.7, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.3)
#[gtest]
#[tokio::test]
async fn o_ent_cre_9803_a_member_the_context_maps_to_null_is_dropped_whatever_it_holds() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let shop_id = namespace.urn("Shop", "unread")?;
    let shop = Entity::builder().id(shop_id.clone()).entity_type(namespace.entity_type("Shop")?).build()?;
    // The model writes neither an attribute of the type Bogus nor a Property without a value, so both are written as
    // text.
    let dropped: RawJson = r#"{"type": "Bogus"}"#.parse()?;
    let kept: RawJson = r#"{"type": "Property", "value": 3, "dropped": {"type": "Property"}}"#.parse()?;
    let document = UncheckedDocument::from_entity(&shop, Lossless::Normalized)
        .set_member("dropped", &dropped)
        .set_member("kept", &kept);
    let request = clients.writer.unchecked(&CreateEntity::builder().entity(&shop).build())?.document(&document);
    let created = clients.writer.send_unchecked(request).await;
    expect_that!(&created, answered(StatusCode::CREATED));
    let retrieved = clients
        .linked
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("kept", property().value(3).sub_attribute_count(0)));
    expect_that!(dropped_names_held(retrieved.body()), len(eq(0)));
    Ok(())
}
