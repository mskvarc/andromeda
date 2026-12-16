//! The default language's own entry and any entry read under a default language or direction answer strings.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    json_literal_contexts::{Route, reader},
    namespace::Namespace,
    street_languages::{DEFAULTS, ENGLISH, FRENCH, StreetBuilding},
};
use googletest::prelude::*;
use ngsi_ld::query::language_filter::LanguageFilter;

/// Pins: Retrieve Entity of a Building whose `street` `LanguageProperty` holds fr "Grand Place" and en "Great Square",
/// read under a stored @context setting `"@language": "fr"` and under one setting `"@direction": "rtl"`, answers
/// `street` with lang=fr as a Property with the JSON strings value "Grand Place" and lang "fr", and with lang=* as a
/// Property holding one of the entries as the JSON strings value and lang
/// Clause: 4.15, 5.7.1.5
/// Recorded: lang=fr asks for the default language of the first @context, which JSON-LD value compaction would write
/// as a bare string anyway; the broker answers a JSON string under the second @context too
#[gtest]
#[tokio::test]
async fn n_qry_lng_9004_the_default_languages_entry_and_any_entry_answer_strings_under_a_default() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let building = StreetBuilding::create(&broker, &namespace, "1", None).await?;
    for terms in DEFAULTS {
        let client = reader(&broker, &namespace, Route::Walk, terms).await?;
        let french = client.entities().retrieve(&building.id).lang("fr".parse::<LanguageFilter>()?).send().await?;
        expect_that!(french.body(), has_attribute("street", property().value(FRENCH).lang("fr")), "{terms:?}");
        let any = client.entities().retrieve(&building.id).lang("*".parse::<LanguageFilter>()?).send().await?;
        expect_that!(
            any.body(),
            any![
                has_attribute("street", property().value(FRENCH).lang("fr")),
                has_attribute("street", property().value(ENGLISH).lang("en"))
            ],
            "{terms:?}"
        );
    }
    Ok(())
}
