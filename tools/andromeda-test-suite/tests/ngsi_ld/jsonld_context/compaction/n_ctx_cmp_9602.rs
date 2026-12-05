//! A scope is answered as value objects under a @context with a default language or direction.

use andromeda_test_suite::{
    broker,
    core_string_reads::{CoreString, SCOPES, Spelling, create_core_strings, expect_core_string},
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::Probe,
    namespace::Namespace,
};
use googletest::prelude::*;
use serde_json::json;

/// Pins: an Entity created with the `scope` `["/Madrid", "/Fleet"]`, read with Retrieve Entity and Query Entities in
/// the normalized, concise and `keyValues` representations, answers 200 with the `scope` `[{"@value": "/Madrid"},
/// {"@value": "/Fleet"}]` under a stored @context setting `"@language": "fr"` or `"@direction": "rtl"`, each one the
/// walk decides alone, with an `@index` term and with an `@nest` term, and with the bare Scopes under the Core
/// @context
/// Clause: 4.18, 5.5.7, JSON-LD 1.1 API section 6.3.2
///
/// The Core @context gives `scope` no type mapping, and a Scope is stored as an untagged String, which value
/// compaction writes as a value object under a default language or base direction.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9602_a_scope_is_answered_as_value_objects_under_a_default_language_or_direction() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    create_core_strings(&broker, &namespace, &probe, Spelling::Bare).await?;
    let [first, second] = SCOPES;
    for terms in [Terms::Language, Terms::Direction] {
        for route in [Route::Walk, Route::Index, Route::Nest] {
            let client = reader(&broker, &namespace, route, terms).await?;
            let expected = json!([{"@value": first}, {"@value": second}]);
            expect_core_string(&client, &probe, CoreString::Scope, &expected, &format!("{terms:?}, {route:?}")).await?;
        }
    }
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    expect_core_string(&core, &probe, CoreString::Scope, &json!(SCOPES), "Core").await?;
    Ok(())
}
