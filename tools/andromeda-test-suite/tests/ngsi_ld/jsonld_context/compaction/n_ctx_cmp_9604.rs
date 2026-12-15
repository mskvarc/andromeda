//! The Core Strings written bare under a default language are stored untagged.

use andromeda_test_suite::{
    broker,
    core_string_reads::{CoreString, CoreStringProbes, SCOPES, Spelling, expect_core_string},
    json_literal_contexts::{Route, Terms, reader, stored_context},
    namespace::Namespace,
};
use googletest::prelude::*;
use ngsi_ld::model::Context;
use sonic_rs::json;

/// Pins: an Entity created under a stored @context setting `"@language": "fr"` with the bare `unitCode` `CEL` on a
/// Property, `MTR` on a `GeoProperty` and `CEL` on a `ListProperty` and the bare `scope` `["/Madrid", "/Fleet"]`, and
/// an Entity created under the same @context whose Property carries an `ngsildproof` with a bare `entityIdSealed`,
/// answer 201, and read back with each String bare under the same @context and under the Core @context, in every
/// representation that holds it
/// Clause: 4.5.2.2, 4.18, 5.5.7, Table 5.2.4-1, Table 5.2.5-1, JSON-LD 1.1 API section 6.3.2
/// Recorded: expansion tags each bare String with the default language, but `unitCode`, `scope` and `entityIdSealed`
/// are NGSI-LD Strings, which carry no language (Tables 5.2.4-1 and 5.2.5-1, clause 4.5.2.2), so Andromeda stores each
/// untagged and answers it as a JSON string under every @context, which a client writes back as it read it.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9604_the_core_strings_written_bare_under_a_default_language_are_stored_untagged() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let french = stored_context(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let writer = broker.with_context(Context::Single(french.entry()?))?;
    let probes = CoreStringProbes::create(&writer, &namespace, 0, Spelling::Bare).await?;
    let under_french = reader(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    for (client, label) in [(&under_french, "fr"), (&core, "Core")] {
        for (string, code) in probes.names.unit_codes() {
            expect_core_string(client, &probes.probe, string, &json!(code), label).await?;
        }
        expect_core_string(client, &probes.probe, CoreString::Scope, &json!(SCOPES), label).await?;
        let seal = CoreString::Seal(&probes.seal);
        expect_core_string(client, &probes.sealed, seal, &json!(probes.sealed.id.as_str()), label).await?;
    }
    Ok(())
}
