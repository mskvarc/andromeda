//! A linked entity holding the Core Strings is joined inline and flat under a context with a default language.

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
    model::{DateTime, Entity, Lossless, Property},
};
use sonic_rs::json;

/// Pins: Retrieve Entity with `joinLevel=1` and `join=inline`, and with `join=flat`, of an Entity whose Relationship
/// targets an Entity holding the `scope` `/Madrid`, a Property with the `unitCode` `CEL` and a Property holding
/// `"plain"`, under a stored @context setting `"@language": "fr"`, answers 200 with the Linked Entity nested inline, and
/// appended to the flat array, holding the `scope` and the `unitCode` as bare strings and the Property value as the
/// value object `{"@value": "plain"}`
/// Clause: 4.5.23, 4.6.4, 4.18, 5.5.7, Table 5.2.4-1, Table 5.2.5-1, JSON-LD 1.1 API section 6.3.2
/// Recorded: the Linked Entity is compacted under the request's @context as the Entity holding the Relationship is, so
/// its untagged Property value keeps the value object a default language gives it (JSON-LD 1.1 API section 6.3.2).
/// `scope` and `unitCode` are Strings (Tables 5.2.4-1 and 5.2.5-1), which Andromeda answers as JSON strings under every
/// @context.
#[gtest]
#[tokio::test]
async fn n_lnk_ret_9600_a_linked_entity_holding_the_core_strings_is_joined_inline_and_flat_under_a_default_language() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let building_id = namespace.urn("Building", "language")?;
    let vehicle_id = namespace.urn("Vehicle", "language")?;
    let building = Entity::builder()
        .id(building_id.clone())
        .entity_type(namespace.entity_type("Building")?)
        .scope("/Madrid")
        .property("temperature", Property::builder(21).unit_code(UnitCode::Cel))
        .property("label", Property::builder("plain").observed_at("2022-08-09T18:25:02Z".parse::<DateTime>()?))
        .build()?;
    broker.entities().create(&building).send().await?.done()?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .relationship("refBuilding", building_id.clone())
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let client = reader(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let inline = RetrieveEntity::builder()
        .id(&vehicle_id)
        .format(Lossless::Normalized)
        .join(Some(InlineJoin::Inline))
        .join_level(1.try_into()?)
        .build();
    let answer = client.send_unchecked(client.unchecked(&inline)?).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    let body = answer.into_body();
    expect_that!(&body, json_equals("$.refBuilding.entity.id", building_id.to_string()));
    expect_that!(&body, json_equals("$.refBuilding.entity.scope", "/Madrid"));
    expect_that!(&body, json_equals("$.refBuilding.entity.temperature.unitCode", "CEL"));
    expect_that!(&body, json_equals("$.refBuilding.entity.label.value", json!({"@value": "plain"})));
    let flat = RetrieveEntity::flattened_builder()
        .id(&vehicle_id)
        .format(Lossless::Normalized)
        .join_level(1.try_into()?)
        .build();
    let answer = client.send_unchecked(client.unchecked(&flat)?).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    let body = answer.into_body();
    let linked = format!("$[?@.id == '{building_id}']");
    expect_that!(&body, json_equals(&format!("{linked}.scope"), "/Madrid"));
    expect_that!(&body, json_equals(&format!("{linked}.temperature.unitCode"), "CEL"));
    expect_that!(&body, json_equals(&format!("{linked}.label.value"), json!({"@value": "plain"})));
    Ok(())
}
