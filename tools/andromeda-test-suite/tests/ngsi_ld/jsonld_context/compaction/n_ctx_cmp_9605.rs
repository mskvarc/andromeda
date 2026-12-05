//! The Core Strings are answered under the @value keyword where the @context aliases it.

use andromeda_test_suite::{
    broker,
    core_string_reads::{CoreString, POINT_TEXT, SCOPES, Spelling, create_core_strings, expect_core_string},
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::Probe,
    namespace::Namespace,
};
use googletest::prelude::*;
use serde_json::json;

/// Pins: an Entity created with the `unitCode` `CEL` on a Property, `MTR` on a `GeoProperty` and `CEL` on a
/// `ListProperty`, the `scope` `["/Madrid", "/Fleet"]` and a `GeoProperty` whose value is the clause 4.7.2 string of a
/// Point, read in every representation that holds each (the clause 4.7.2 string in the representations of the Entity
/// alone), answers 200 with each String as the value object
/// `{"@value": <string>}` under a stored @context setting `"@language": "fr"` and aliasing `@value` as `val`, that the
/// walk decides alone, that adds an `@index` term and that adds an `@nest` term
/// Clause: 5.5.7, JSON-LD 1.1 section 4.1.6, JSON-LD 1.1 API section 6.3.2
///
/// An alias of a keyword is that keyword wherever it is used (JSON-LD 1.1 section 4.1.6), so a value object written
/// under the keyword itself expands under the @context exactly as one written under its alias does.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9605_the_core_strings_are_answered_under_the_value_keyword_where_the_context_aliases_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    let names = create_core_strings(&broker, &namespace, &probe, Spelling::Bare).await?;
    let [first, second] = SCOPES;
    for route in [Route::Walk, Route::Index, Route::Nest] {
        let client = reader(&broker, &namespace, route, Terms::LanguageValueAlias).await?;
        let label = format!("{route:?}");
        for (string, code) in names.unit_codes() {
            expect_core_string(&client, &probe, string, &json!({"@value": code}), &label).await?;
        }
        let scopes = json!([{"@value": first}, {"@value": second}]);
        expect_core_string(&client, &probe, CoreString::Scope, &scopes, &label).await?;
        let footprint = CoreString::GeoValue(&names.footprint);
        expect_core_string(&client, &probe, footprint, &json!({"@value": POINT_TEXT}), &label).await?;
    }
    Ok(())
}
