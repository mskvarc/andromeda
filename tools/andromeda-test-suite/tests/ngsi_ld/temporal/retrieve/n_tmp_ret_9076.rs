//! A language-filtered evolution read under a default language or direction answers strings.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    evolution_matcher::has_evolution,
    json_literal_contexts::{Route, reader},
    namespace::Namespace,
    street_languages::{DEFAULTS, ENGLISH, OBSERVED, StreetBuilding},
};
use googletest::prelude::*;
use ngsi_ld::{
    model::DateTime,
    query::{language_filter::LanguageFilter, temporal_query},
};

/// Pins: Retrieve Temporal Evolution with lang=en of a Building whose `street` `LanguageProperty` holds fr "Grand
/// Place" and en "Great Square" observed on 2026-01-01 and 2026-01-02, read under a stored @context setting
/// `"@language": "fr"` and under one setting `"@direction": "rtl"`, answers each instance of `street` as a Property
/// with the JSON strings value "Great Square" and lang "en"
/// Clause: 4.15, Table 6.19.3.1-1
#[gtest]
#[tokio::test]
async fn n_tmp_ret_9076_a_language_filtered_evolution_answers_strings_under_a_default_language_or_direction() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let building = StreetBuilding::create_evolution(&broker, &namespace, "1").await?;
    for terms in DEFAULTS {
        let client = reader(&broker, &namespace, Route::Walk, terms).await?;
        let retrieved = client
            .temporal()
            .retrieve(&building.id)
            .temporal_q(temporal_query::after("2000-01-01T00:00:00Z".parse()?))
            .lang("en".parse::<LanguageFilter>()?)
            .send()
            .await?;
        expect_that!(retrieved.body(), has_evolution("street", len(eq(OBSERVED.len()))), "{terms:?}");
        for observed in OBSERVED {
            expect_that!(
                retrieved.body(),
                has_evolution(
                    "street",
                    contains(property().value(ENGLISH).lang("en").observed_at(observed.parse::<DateTime>()?))
                ),
                "{terms:?}"
            );
        }
    }
    Ok(())
}
