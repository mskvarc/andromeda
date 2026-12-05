//! A unitCode written under a default language is stored untagged.

use andromeda_test_suite::{
    broker,
    core_string_reads::{Spelling, create_core_strings, expect_core_string},
    json_literal_contexts::{Route, Terms, reader, stored_context},
    json_literal_probes::Probe,
    namespace::Namespace,
};
use googletest::prelude::*;
use ngsi_ld::model::Context;
use serde_json::json;

/// Pins: an Entity created under a stored @context setting `"@language": "fr"` with the bare `unitCode` `CEL` on a
/// Property, `MTR` on a `GeoProperty` and `CEL` on a `ListProperty` answers 201, and reads back with each `unitCode`
/// as the value object `{"@value": <code>}` under the same @context and as the bare code under the Core @context
/// Clause: 5.5.7, Table 5.2.5-1, JSON-LD 1.1 API section 6.3.2
///
/// Expansion tags the bare code with the default language, but a `unitCode` is an NGSI-LD String, which carries no
/// language (Table 5.2.5-1), so the broker stores the untagged code, read back as any untagged code is.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9604_a_unit_code_written_under_a_default_language_is_stored_untagged() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    let french = stored_context(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let writer = broker.with_context(Context::Single(french.entry()?))?;
    let names = create_core_strings(&writer, &namespace, &probe, Spelling::Bare).await?;
    let under_french = reader(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    for (string, code) in names.unit_codes() {
        expect_core_string(&under_french, &probe, string, &json!({"@value": code}), "fr").await?;
        expect_core_string(&core, &probe, string, &json!(code), "Core").await?;
    }
    Ok(())
}
