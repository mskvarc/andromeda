//! A geometry string is answered as its geometry object under a @context with a default language.

use andromeda_test_suite::{
    broker,
    core_string_reads::{Spelling, create_core_strings, point_object},
    geometry_strings::expect_geometry_everywhere,
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::Probe,
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: an Entity created with a `GeoProperty` whose value is the clause 4.7.2 string of a Point, read with Retrieve
/// Entity, Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution in every representation each
/// offers, each query by GET and by POST, and with Retrieve Entity and Query Entities in the `GeoJSON` representation,
/// answers 200 with the value as the geometry object the string encodes, never as a value object or a string, under a
/// stored @context setting `"@language": "fr"` that the walk decides alone, that adds an `@index` term and that adds
/// an `@nest` term, and under the Core @context
/// Clause: 4.7.1, 4.7.2, 4.5.16, Table 5.2.7-1, 5.5.7, JSON-LD 1.1 API section 6.3.2
///
/// The string is one spelling of the geometry, held as the geometry it encodes, so value compaction writes a geometry
/// object whatever default language the @context sets.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9603_a_geometry_string_is_answered_as_its_geometry_object_under_a_default_language() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    let names = create_core_strings(&broker, &namespace, &probe, Spelling::Bare).await?;
    for route in [Route::Walk, Route::Index, Route::Nest] {
        let client = reader(&broker, &namespace, route, Terms::Language).await?;
        expect_geometry_everywhere(&client, &probe, &names.footprint, &point_object(), &format!("{route:?}")).await?;
    }
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    expect_geometry_everywhere(&core, &probe, &names.footprint, &point_object(), "Core").await?;
    Ok(())
}
