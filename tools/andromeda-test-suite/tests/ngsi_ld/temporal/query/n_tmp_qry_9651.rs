//! A language-filtered temporal query under a default language or direction answers strings.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    evolution_matcher::has_evolution,
    json_literal_contexts::{Route, reader},
    namespace::Namespace,
    nth::nth,
    street_languages::{DEFAULTS, ENGLISH, OBSERVED, StreetBuilding},
};
use googletest::prelude::*;
use ngsi_ld::{
    model::DateTime,
    query::{language_filter::LanguageFilter, temporal_query},
};

/// Pins: Query Temporal Evolution of Entities of the type of a Building whose `street` `LanguageProperty` holds fr
/// "Grand Place" and en "Great Square" observed on 2026-01-01 and 2026-01-02, with lang=en, read under a stored
/// @context setting `"@language": "fr"` and under one setting `"@direction": "rtl"`, answers the Building with each
/// instance of `street` as a Property with the JSON strings value "Great Square" and lang "en"
/// Clause: 4.15, Table 6.18.3.2-1
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9651_a_language_filtered_temporal_query_answers_strings_under_a_default_language_or_direction() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let building = StreetBuilding::create_evolution(&broker, &namespace, "1").await?;
    for terms in DEFAULTS {
        let client = reader(&broker, &namespace, Route::Walk, terms).await?;
        let page = client
            .temporal()
            .query(temporal_query::after("2000-01-01T00:00:00Z".parse()?))
            .entity_type(&building.entity_type)
            .lang("en".parse::<LanguageFilter>()?)
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "{terms:?}");
        for observed in OBSERVED {
            expect_that!(
                page.items(),
                nth(
                    0,
                    has_evolution(
                        "street",
                        contains(property().value(ENGLISH).lang("en").observed_at(observed.parse::<DateTime>()?))
                    )
                ),
                "{terms:?}"
            );
        }
    }
    Ok(())
}
