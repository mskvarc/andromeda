//! The none entry read under a default language or direction answers strings.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    json_literal_contexts::{Route, reader},
    namespace::Namespace,
    street_languages::{DEFAULTS, StreetBuilding},
};
use googletest::prelude::*;
use ngsi_ld::query::language_filter::LanguageFilter;

/// The `@none` entry of the Building's `street`.
const NONE: &str = "Grote Markt";

/// Pins: Retrieve Entity with lang=de of a Building whose `street` `LanguageProperty` holds fr "Grand Place", en
/// "Great Square" and @none "Grote Markt", read under a stored @context setting `"@language": "fr"` and under one
/// setting `"@direction": "rtl"`, answers `street` as a Property with the JSON strings value "Grote Markt" and lang
/// "@none"
/// Clause: 4.15, 5.7.1.5, 5.7.2.5
#[gtest]
#[tokio::test]
async fn n_qry_lng_9005_the_none_entry_answers_strings_under_a_default_language_or_direction() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let building = StreetBuilding::create(&broker, &namespace, "1", Some(NONE)).await?;
    for terms in DEFAULTS {
        let client = reader(&broker, &namespace, Route::Walk, terms).await?;
        let retrieved = client.entities().retrieve(&building.id).lang("de".parse::<LanguageFilter>()?).send().await?;
        expect_that!(retrieved.body(), has_attribute("street", property().value(NONE).lang("@none")), "{terms:?}");
    }
    Ok(())
}
