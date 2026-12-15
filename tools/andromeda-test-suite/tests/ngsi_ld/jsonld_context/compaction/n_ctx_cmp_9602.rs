//! A scope is answered as bare Scopes under a @context with a default language or direction.

use andromeda_test_suite::{
    broker,
    core_string_reads::{CoreString, SCOPES, Spelling, create_core_strings, expect_core_string},
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::Probe,
    namespace::Namespace,
};
use googletest::prelude::*;
use sonic_rs::json;

/// Pins: an Entity created with the `scope` `["/Madrid", "/Fleet"]`, read with Retrieve Entity and Query Entities in
/// the normalized, concise and `keyValues` representations and with Retrieve and Query Temporal Evolution in the
/// normalized and `temporalValues` representations, each query by GET and by POST, answers 200 with the `scope`, and
/// the value of the one instance of its Scope history, `["/Madrid", "/Fleet"]` under a stored @context setting
/// `"@language": "fr"` or `"@direction": "rtl"`, each one the walk decides alone, with an `@index` term and with an
/// `@nest` term, and under the Core @context
/// Clause: 4.5.6, 4.18, 5.5.7, Table 5.2.4-1, JSON-LD 1.1 API section 6.3.2
/// Recorded: JSON-LD 1.1 API section 6.3.2 compacts an untagged string under the Core `scope` term, which has no type
/// mapping, to a value object where a default language or base direction is in force. Table 5.2.4-1 types `scope` as
/// String or String[], so Andromeda answers each Scope as a JSON string under every @context, in the Entity and in its
/// Scope history alike.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9602_a_scope_is_answered_as_bare_scopes_under_a_default_language_or_direction() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    create_core_strings(&broker, &namespace, &probe, Spelling::Bare).await?;
    for terms in [Terms::Language, Terms::Direction] {
        for route in [Route::Walk, Route::Index, Route::Nest] {
            let client = reader(&broker, &namespace, route, terms).await?;
            expect_core_string(&client, &probe, CoreString::Scope, &json!(SCOPES), &format!("{terms:?}, {route:?}")).await?;
        }
    }
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    expect_core_string(&core, &probe, CoreString::Scope, &json!(SCOPES), "Core").await?;
    Ok(())
}
