//! The Core Strings written as value objects are admitted and stored as the bare Strings.

use andromeda_test_suite::{
    broker,
    core_string_reads::{CoreString, POINT_TEXT, SCOPES, Spelling, create_core_strings, expect_core_string},
    json_literal_contexts::{Route, Terms, reader, stored_context},
    json_literal_probes::Probe,
    namespace::Namespace,
};
use googletest::prelude::*;
use ngsi_ld::model::Context;
use serde_json::json;

/// Pins: an Entity created with the `unitCode`s `{"@value": "CEL"}` on a Property, `{"@value": "MTR"}` on a
/// `GeoProperty` and `{"@value": "CEL"}` on a `ListProperty`, the `scope` `[{"@value": "/Madrid"}, {"@value":
/// "/Fleet"}]` and a `GeoProperty` whose value is the clause 4.7.2 string of a Point as a value object answers 201,
/// under the Core @context and under a stored @context setting `"@language": "fr"`, and each reads back under the
/// Core @context with every String bare (the clause 4.7.2 string in the representations of the Entity alone)
/// Clause: 4.7.2, 4.18, 5.5.7, Table 5.2.5-1, JSON-LD 1.1 API section 6.3.2
///
/// A value object holding a string expands to the untagged string, as a bare string does under the Core @context, so
/// either form writes the same NGSI-LD String.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9600_the_core_strings_written_as_value_objects_are_admitted_and_stored_as_the_bare_strings() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let french = stored_context(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let writers = [broker.clone(), broker.with_context(Context::Single(french.entry()?))?];
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    for (index, writer) in writers.iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        let names = create_core_strings(writer, &namespace, &probe, Spelling::ValueObjects).await?;
        let label = format!("writer {index}");
        for (string, code) in names.unit_codes() {
            expect_core_string(&core, &probe, string, &json!(code), &label).await?;
        }
        expect_core_string(&core, &probe, CoreString::Scope, &json!(SCOPES), &label).await?;
        expect_core_string(&core, &probe, CoreString::GeoValue(&names.footprint), &json!(POINT_TEXT), &label).await?;
    }
    Ok(())
}
