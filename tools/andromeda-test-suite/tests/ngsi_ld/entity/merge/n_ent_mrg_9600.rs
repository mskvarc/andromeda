//! A merge removes what the Null written as a value object names.

use andromeda_test_suite::{
    attribute_matcher::property,
    attribute_member::Member,
    broker,
    entity_matcher::{has_attribute, lacks_attribute},
    namespace::Namespace,
    outcome::Done,
    problem::answered,
};
use cefact_units::UnitCode;
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::MergeEntity},
    model::{Entity, EntityFragment, Lossless, NgsiLdMediaType, Property, RawJson},
};

/// Pins: Merge Entity of an Entity holding the Properties `temperature`, `humidity`, `level` and `pressure`, each with
/// the `unitCode` `CEL`, with a Fragment writing `temperature` as `{"@value": "urn:ngsi-ld:null"}`, `level` as
/// `[{"@value": "urn:ngsi-ld:null"}]`, `humidity` as a Property whose `value` is `{"@value": "urn:ngsi-ld:null"}` and
/// `pressure` as a Property of `value` 5 whose `unitCode` is `{"@value": "urn:ngsi-ld:null"}`, answers 204, and
/// Retrieve Entity answers no `temperature`, no `level`, no `humidity`, and `pressure` of value 5 without `unitCode`
/// Clause: 5.5.12, 4.5.0, JSON-LD 1.1 API section 6.3.2
///
/// A value object holding the Null expands to the Null the bare string expands to, and it is the form compaction
/// writes the Null in under a default language, so a merge removes by it whatever the bare Null removes.
#[gtest]
#[tokio::test]
async fn n_ent_mrg_9600_a_merge_removes_what_the_null_written_as_a_value_object_names() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let id = namespace.urn("Station", "value-object-null")?;
    let celsius = |value: i32| Property::builder(value).unit_code(UnitCode::Cel);
    let station = Entity::builder()
        .id(id.clone())
        .entity_type(namespace.entity_type("Station")?)
        .property("temperature", celsius(21))
        .property("level", celsius(2))
        .property("humidity", celsius(40))
        .property("pressure", celsius(1))
        .build()?;
    broker.entities().create(&station).send().await?.done()?;
    let fragment = EntityFragment::builder().build()?;
    // The model has no place for a member written as a value object, so the members are written as text.
    let document = UncheckedDocument::try_from(fragment.render(Lossless::Normalized))?
        .set_member("temperature", &r#"{"@value": "urn:ngsi-ld:null"}"#.parse::<RawJson>()?)
        .set_member("level", &r#"[{"@value": "urn:ngsi-ld:null"}]"#.parse::<RawJson>()?)
        .set_member(
            "humidity",
            &r#"{"type": "Property", "value": {"@value": "urn:ngsi-ld:null"}}"#.parse::<RawJson>()?,
        )
        .set_member(
            "pressure",
            &r#"{"type": "Property", "value": 5, "unitCode": {"@value": "urn:ngsi-ld:null"}}"#.parse::<RawJson>()?,
        );
    let request = broker
        .unchecked(&MergeEntity::builder().id(&id).fragment(&fragment).build())?
        .document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT));
    let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(&id).send().await?;
    let entity = retrieved.body();
    expect_that!(
        entity,
        all!(
            lacks_attribute("temperature"),
            lacks_attribute("level"),
            lacks_attribute("humidity"),
            has_attribute("pressure", property().value(5).without(Member::UnitCode))
        )
    );
    Ok(())
}
