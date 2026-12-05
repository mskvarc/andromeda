//! A language map entry holding no string is bad request data.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
    value::object,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, ErrorType, LanguageMap, LanguageProperty, LanguageText, NgsiLdMediaType, Value},
};

/// Pins: Create Entity with the `LanguageProperty` label whose languageMap is `{"fr": "x", "en": []}` answers 400
/// `BadRequestData` naming /label/languageMap/en, and with the Property p whose value is
/// `{"languageMap": {"en": [], "fr": "x"}}` answers 400 `BadRequestData` naming /p/value/languageMap/en; neither
/// Entity is created
/// Clause: 4.5.18, 4.6.4, 5.5.4, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm step 13.7.4.2)
/// Recorded: 4.6.4 asks for a value back as written; expansion keeps a language map key only for the strings under
/// it, so a key holding an empty array is dropped; Andromeda refuses it with `BadRequestData` naming where it stands
/// rather than store the map without it
#[gtest]
#[tokio::test]
async fn o_ent_cre_9800_a_language_map_entry_holding_no_string_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_type = namespace.entity_type("Shop")?;
    let in_property_id = namespace.urn("Shop", "empty-in-language-property")?;
    let labels = LanguageMap::try_from_pairs([("fr", LanguageText::from("x")), ("en", LanguageText::Multiple(Vec::new()))])?;
    let in_property = Entity::builder()
        .id(in_property_id.clone())
        .entity_type(shop_type.clone())
        .language_property("label", LanguageProperty::builder(labels))
        .build()?;
    let answer = broker.with_responses().entities().create(&in_property).send().await;
    expect_that!(
        &answer,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/label/languageMap/en")
    );
    let in_value_id = namespace.urn("Shop", "empty-in-value")?;
    let in_value = Entity::builder()
        .id(in_value_id.clone())
        .entity_type(shop_type)
        .property(
            "p",
            object([("languageMap", object([("en", Value::Array(Vec::new())), ("fr", Value::from("x"))]))]),
        )
        .build()?;
    let answer_2 = broker.with_responses().entities().create(&in_value).send().await;
    expect_that!(
        &answer_2,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/p/value/languageMap/en")
    );
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    for id in [&in_property_id, &in_value_id] {
        let retrieved = json.entities().retrieve(id).send().await;
        expect_that!(&retrieved, answered(StatusCode::NOT_FOUND), "{id}");
    }
    Ok(())
}
