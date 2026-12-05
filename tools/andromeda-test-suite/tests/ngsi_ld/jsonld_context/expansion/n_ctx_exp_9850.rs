//! A value-object Null under a term typed @json is JSON data, not a removal.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    entity_matcher::{has_attribute, lacks_attribute},
    json_literal_contexts::{Route, Terms, stored_context},
    namespace::Namespace,
    outcome::Done,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::MergeEntity},
    model::{Context, Entity, EntityFragment, ErrorType, Lossless, NgsiLdMediaType, RawJson},
};

/// Pins: Merge Entity of a Building holding the Property named by the IRI `settings` expands to, 1, under a stored
/// @context typing `settings` `@json`, with a Fragment writing `settings` as `{"@value": "urn:ngsi-ld:null"}` answers
/// 400 `BadRequestData` and Retrieve Entity answers the Property 1; with a Fragment writing `settings` as
/// `"urn:ngsi-ld:null"` it answers 204 and Retrieve Entity answers no such Property
/// Clause: 5.5.12, 4.5.0, 5.5.4, JSON-LD 1.1 API section 5.1.2 step 13.6
///
/// A term typed `@json` takes its value as one JSON literal, never expanded. The literal of the bare string is the
/// Null, which removes the Attribute; the literal of an object is JSON data, which is no Attribute.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9850_a_value_object_null_under_a_term_typed_json_is_json_data_not_a_removal() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let settings = namespace.expanded_term("settings")?;
    let id = namespace.urn("Building", "json-term-null")?;
    let building = Entity::builder()
        .id(id.clone())
        .entity_type(namespace.entity_type("Building")?)
        .property(settings.as_str(), 1)
        .build()?;
    broker.entities().create(&building).send().await?.done()?;
    let stored = stored_context(&broker, &namespace, Route::Walk, Terms::Settings).await?;
    let writer = broker.with_context(Context::Single(stored.entry()?))?;
    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let fragment = EntityFragment::builder().build()?;
    let value_object: RawJson = r#"{"@value": "urn:ngsi-ld:null"}"#.parse()?;
    let document = UncheckedDocument::try_from(fragment.render(Lossless::Normalized))?.set_member("settings", &value_object);
    let request = writer
        .unchecked(&MergeEntity::builder().id(&id).fragment(&fragment).build())?
        .document(&document);
    expect_that!(
        &writer.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData)
    );
    let retrieved = reader.entities().retrieve(&id).send().await?;
    expect_that!(retrieved.body(), has_attribute(&settings, any_attribute().value(1)));
    let null: RawJson = r#""urn:ngsi-ld:null""#.parse()?;
    let document_2 = UncheckedDocument::try_from(fragment.render(Lossless::Normalized))?.set_member("settings", &null);
    let request_2 = writer
        .unchecked(&MergeEntity::builder().id(&id).fragment(&fragment).build())?
        .document(&document_2);
    expect_that!(&writer.send_unchecked(request_2).await, answered(StatusCode::NO_CONTENT));
    let retrieved_2 = reader.entities().retrieve(&id).send().await?;
    expect_that!(retrieved_2.body(), lacks_attribute(&settings));
    Ok(())
}
