//! A linked entity holding a unitCode is joined inline under a context with a default language.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    json_literal_contexts::{Route, Terms, reader},
    namespace::Namespace,
    outcome::Done,
};
use cefact_units::UnitCode;
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::{InlineJoin, RetrieveEntity},
    model::{Entity, Lossless, Property},
};

/// Pins: Retrieve Entity with `join=inline` and `joinLevel=1` of an Entity whose Relationship targets an Entity
/// holding a Property with the `unitCode` `CEL`, under a stored @context setting `"@language": "fr"`, answers 200 with
/// the Linked Entity nested and its `unitCode` as the value object `{"@value": "CEL"}`
/// Clause: 4.5.23, 5.5.7, Table 5.2.5-1, JSON-LD 1.1 API section 6.3.2
///
/// The Linked Entity is compacted under the request's @context as the Entity holding the Relationship is, so its
/// untagged code is the value object a default language keeps.
#[gtest]
#[tokio::test]
async fn n_lnk_ret_9600_a_linked_entity_holding_a_unit_code_is_joined_inline_under_a_default_language() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let building_id = namespace.urn("Building", "language")?;
    let vehicle_id = namespace.urn("Vehicle", "language")?;
    let building = Entity::builder()
        .id(building_id.clone())
        .entity_type(namespace.entity_type("Building")?)
        .property("temperature", Property::builder(21).unit_code(UnitCode::Cel))
        .build()?;
    broker.entities().create(&building).send().await?.done()?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .relationship("refBuilding", building_id.clone())
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let client = reader(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let joined = RetrieveEntity::builder()
        .id(&vehicle_id)
        .format(Lossless::Normalized)
        .join(Some(InlineJoin::Inline))
        .join_level(1.try_into()?)
        .build();
    let answer = client.send_unchecked(client.unchecked(&joined)?).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    let body = answer.into_body();
    expect_that!(&body, json_equals("$.refBuilding.entity.id", building_id.to_string()));
    expect_that!(
        &body,
        json_equals("$.refBuilding.entity.temperature.unitCode", serde_json::json!({"@value": "CEL"}))
    );
    Ok(())
}
