//! A language-filtered `LanguageProperty` read under a default language or direction answers strings in every
//! representation.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    json_literal_contexts::{Route, reader},
    namespace::Namespace,
    simplified_matcher::has_value,
    street_languages::{DEFAULTS, ENGLISH, StreetBuilding},
};
use googletest::prelude::*;
use ngsi_ld::{model::Lossless, query::language_filter::LanguageFilter};

/// Pins: Retrieve Entity with lang=en of a Building whose `street` `LanguageProperty` holds fr "Grand Place" and en
/// "Great Square", read under a stored @context setting `"@language": "fr"` and under one setting `"@direction": "rtl"`,
/// answers `street` as a Property with the JSON strings value "Great Square" and lang "en" in the normalized and the
/// concise representations, and as the JSON string "Great Square" in the simplified one
/// Clause: 4.15, 4.5.1, 4.5.3, 5.7.1.5
/// Recorded: clause 4.15 answers a string for the language asked for; the Core @context gives `value` and `lang` no
/// type mapping, so JSON-LD value compaction under a default language or direction (JSON-LD 1.1 API section 6.3.2)
/// would write them as value objects
#[gtest]
#[tokio::test]
async fn n_qry_lng_9003_a_language_filtered_property_under_a_default_language_or_direction_answers_strings() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let building = StreetBuilding::create(&broker, &namespace, "1", None).await?;
    let english = "en".parse::<LanguageFilter>()?;
    for terms in DEFAULTS {
        let client = reader(&broker, &namespace, Route::Walk, terms).await?;
        let normalized = client.entities().retrieve(&building.id).lang(english.clone()).send().await?;
        expect_that!(normalized.body(), has_attribute("street", property().value(ENGLISH).lang("en")), "{terms:?}");
        let concise = client
            .entities()
            .retrieve(&building.id)
            .form(Lossless::Concise)
            .lang(english.clone())
            .send()
            .await?;
        expect_that!(concise.body(), has_attribute("street", property().value(ENGLISH).lang("en")), "{terms:?}");
        let simplified = client.entities().retrieve_simplified(&building.id).lang(english.clone()).send().await?;
        expect_that!(simplified.body(), has_value("street", ENGLISH), "{terms:?}");
    }
    Ok(())
}
