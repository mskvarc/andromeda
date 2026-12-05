//! A merged language map keyed by @value is refused, not read as the Null.

use andromeda_test_suite::{attribute_matcher::any_attribute, broker, entity_matcher::has_attribute, namespace::Namespace, outcome::Done, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::MergeEntity},
    model::{Entity, EntityFragment, ErrorType, LanguageMap, LanguageProperty, Lossless, NgsiLdMediaType, RawJson},
};

/// Pins: Merge Entity of a Building holding the `LanguageProperty` street with en "Champ de Mars", with a Fragment
/// writing street as a `LanguageProperty` whose `languageMap` is `{"@value": "urn:ngsi-ld:null"}`, answers 400
/// `BadRequestData`, and Retrieve Entity answers street with en "Champ de Mars"
/// Clause: 4.5.18, 5.5.12, 5.5.4, JSON-LD 1.1 API section 5.1.2 step 13.7
///
/// The `@language` container of `languageMap` makes every key of the object a language tag, so the object is a language
/// map keyed by `@value`, which is no BCP 47 tag, and holds no Null deleting the map.
#[gtest]
#[tokio::test]
async fn n_ent_mrg_9850_a_merged_language_map_keyed_by_value_is_refused_not_read_as_the_null() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let id = namespace.urn("Building", "language-map-value-key")?;
    let building = Entity::builder()
        .id(id.clone())
        .entity_type(namespace.entity_type("Building")?)
        .language_property("street", LanguageProperty::builder(LanguageMap::try_from_pairs([("en", "Champ de Mars")])?))
        .build()?;
    broker.entities().create(&building).send().await?.done()?;
    let fragment = EntityFragment::builder().build()?;
    let street: RawJson = r#"{"type": "LanguageProperty", "languageMap": {"@value": "urn:ngsi-ld:null"}}"#.parse()?;
    let document = UncheckedDocument::try_from(fragment.render(Lossless::Normalized))?.set_member("street", &street);
    let request = broker
        .unchecked(&MergeEntity::builder().id(&id).fragment(&fragment).build())?
        .document(&document);
    expect_that!(
        &broker.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData)
    );
    let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(&id).send().await?;
    expect_that!(retrieved.body(), has_attribute("street", any_attribute().language("en", "Champ de Mars")));
    Ok(())
}
