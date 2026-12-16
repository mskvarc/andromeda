//! Queries by GET and by POST under a default language or direction answer a language-filtered property as strings.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    json_literal_contexts::{Route, reader},
    namespace::Namespace,
    nth::nth,
    street_languages::{DEFAULTS, ENGLISH, StreetBuilding},
};
use googletest::prelude::*;
use ngsi_ld::{http::operation::QueryMethod, query::language_filter::LanguageFilter};

/// Pins: Query Entities of the type of a Building whose `street` `LanguageProperty` holds fr "Grand Place" and en
/// "Great Square", with lang=en, by GET and by POST, read under a stored @context setting `"@language": "fr"` and
/// under one setting `"@direction": "rtl"`, answers the Building with `street` as a Property with the JSON strings
/// value "Great Square" and lang "en"
/// Clause: 4.15, 5.7.2.5, 6.4.3.2, 6.23.3.1
#[gtest]
#[tokio::test]
async fn n_qry_lng_9006_queries_by_get_and_post_answer_a_language_filtered_property_as_strings_under_a_default() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let building = StreetBuilding::create(&broker, &namespace, "1", None).await?;
    let english = "en".parse::<LanguageFilter>()?;
    for terms in DEFAULTS {
        let client = reader(&broker, &namespace, Route::Walk, terms).await?;
        for method in [QueryMethod::Get, QueryMethod::Post] {
            let page = client
                .entities()
                .query()
                .entity_type(&building.entity_type)
                .lang(english.clone())
                .method(method)
                .send()
                .await?;
            expect_that!(page.items(), len(eq(1)), "{terms:?} {method:?}");
            expect_that!(
                page.items(),
                nth(0, has_attribute("street", property().value(ENGLISH).lang("en"))),
                "{terms:?} {method:?}"
            );
        }
    }
    Ok(())
}
