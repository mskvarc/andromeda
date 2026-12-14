//! A Partial Attribute Update naming in its path a term the request's @context maps to null is bad request data.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    null_mapped_names::NullMappingClients,
    outcome::Done,
    problem::problem,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Attribute, AttributeName, Entity, ErrorType, NgsiLdMediaType, Property},
};

/// Pins: Partial Attribute Update of `/attrs/dropped` under a `Link` @context mapping dropped to null answers 400
/// `BadRequestData`, and the dropped 1 an Entity was created with under the Core @context is unchanged
/// Clause: 5.6.4.4, 5.5.4, 5.5.7
/// Recorded: a request path addresses an attribute, which only an IRI names, and a term mapped to null expands to
/// none; Andromeda refuses such a path name with `BadRequestData`, as one that expands to no IRI
#[gtest]
#[tokio::test]
async fn o_att_pat_9032_a_path_name_the_context_maps_to_null_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let clients = NullMappingClients::of(&broker).await?;
    let shop_id = namespace.urn("Shop", "patched")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("dropped", 1)
        .build()?;
    broker.entities().create(&shop).send().await?.done()?;
    let patch = Attribute::from(Property::builder(7).build()?).into_patch();
    let answer = clients
        .linked
        .with_responses()
        .entities()
        .update_attribute(&shop_id, &"dropped".parse::<AttributeName>()?, patch)
        .send()
        .await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("dropped", property().value(1)));
    Ok(())
}
