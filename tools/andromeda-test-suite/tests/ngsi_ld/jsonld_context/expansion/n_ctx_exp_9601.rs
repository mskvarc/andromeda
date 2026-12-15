//! A scope mixing bare Scopes and value objects is admitted.

use andromeda_test_suite::{
    broker,
    core_string_reads::{CoreString, SCOPES, Spelling, create_core_strings, expect_core_string},
    json_literal_contexts::{Route, Terms, reader, stored_context},
    json_literal_probes::Probe,
    namespace::Namespace,
};
use googletest::prelude::*;
use ngsi_ld::model::Context;
use sonic_rs::json;

/// Pins: an Entity created under a stored @context setting `"@language": "fr"` with the `scope` `["/Madrid",
/// {"@value": "/Fleet"}]` answers 201, and reads back with the `scope` `["/Madrid", "/Fleet"]` under the Core
/// @context and under the same @context
/// Clause: 4.18, 5.5.7, Table 5.2.4-1, JSON-LD 1.1 API section 6.3.2
/// Recorded: the array is valid JSON-LD, the bare Scope expanding tagged with the default language and the value
/// object untagged. A Scope is an NGSI-LD String, which carries no language (Table 5.2.4-1), so Andromeda stores both
/// as the untagged Scopes and answers each as a JSON string under every @context.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9601_a_scope_mixing_bare_scopes_and_value_objects_is_admitted() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    let french = stored_context(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let writer = broker.with_context(Context::Single(french.entry()?))?;
    create_core_strings(&writer, &namespace, &probe, Spelling::MixedScope).await?;
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    expect_core_string(&core, &probe, CoreString::Scope, &json!(SCOPES), "Core").await?;
    let under_french = reader(&broker, &namespace, Route::Walk, Terms::Language).await?;
    expect_core_string(&under_french, &probe, CoreString::Scope, &json!(SCOPES), "fr").await?;
    Ok(())
}
