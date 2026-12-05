//! A geometry string is answered as a value object under a @context with a default language.

use andromeda_test_suite::{
    broker,
    core_string_reads::{CoreString, POINT_TEXT, Spelling, create_core_strings, expect_core_string},
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::Probe,
    namespace::Namespace,
};
use googletest::prelude::*;
use serde_json::json;

/// Pins: an Entity created with a `GeoProperty` whose value is the clause 4.7.2 string of a Point, read with Retrieve
/// Entity and Query Entities in the normalized, concise and `keyValues` representations and with Retrieve and Query
/// Temporal Evolution in the normalized and `temporalValues` ones, answers 200 with the value as the value object
/// `{"@value": <string>}` under a stored @context setting `"@language": "fr"` that the walk decides alone, that adds
/// an `@index` term and that adds an `@nest` term, and as the bare string under the Core @context
/// Clause: 4.7.2, 5.5.7, JSON-LD 1.1 API section 6.3.2
///
/// The Core @context gives `value` no type mapping, so the stored string, untagged, is written by value compaction as
/// a value object under a default language.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9603_a_geometry_string_is_answered_as_a_value_object_under_a_default_language() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    let names = create_core_strings(&broker, &namespace, &probe, Spelling::Bare).await?;
    let footprint = CoreString::GeoValue(&names.footprint);
    for route in [Route::Walk, Route::Index, Route::Nest] {
        let client = reader(&broker, &namespace, route, Terms::Language).await?;
        expect_core_string(&client, &probe, footprint, &json!({"@value": POINT_TEXT}), &format!("{route:?}")).await?;
    }
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    expect_core_string(&core, &probe, footprint, &json!(POINT_TEXT), "Core").await?;
    Ok(())
}
