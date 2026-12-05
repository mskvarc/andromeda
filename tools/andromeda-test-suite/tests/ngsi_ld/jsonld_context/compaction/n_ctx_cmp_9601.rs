//! A unitCode is answered as a value object under a @context with a default direction.

use andromeda_test_suite::{
    broker,
    core_string_reads::{Spelling, create_core_strings, expect_core_string},
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::Probe,
    namespace::Namespace,
};
use googletest::prelude::*;
use serde_json::json;

/// Pins: an Entity created with the `unitCode` `CEL` on a Property, `MTR` on a `GeoProperty` and `CEL` on a
/// `ListProperty`, read with Retrieve Entity and Query Entities in the normalized and concise representations and with
/// Retrieve and Query Temporal Evolution in the normalized one, answers 200 with each `unitCode` as the value object
/// `{"@value": <code>}` under a stored @context setting `"@direction": "rtl"` that the walk decides alone, that adds
/// an `@index` term and that adds an `@nest` term
/// Clause: 5.5.7, Table 5.2.5-1, JSON-LD 1.1 API section 6.3.2
///
/// Value compaction writes an untagged string as its bare value only where neither a default language nor a default
/// base direction is in force, so a default direction alone keeps the value object.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9601_a_unit_code_is_answered_as_a_value_object_under_a_default_direction() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    let names = create_core_strings(&broker, &namespace, &probe, Spelling::Bare).await?;
    for route in [Route::Walk, Route::Index, Route::Nest] {
        let client = reader(&broker, &namespace, route, Terms::Direction).await?;
        for (string, code) in names.unit_codes() {
            expect_core_string(&client, &probe, string, &json!({"@value": code}), &format!("{route:?}")).await?;
        }
    }
    Ok(())
}
