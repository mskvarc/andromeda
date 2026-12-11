//! A `JsonProperty` array is answered as written under every context and representation.

use andromeda_test_suite::{
    broker,
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::{Probe, create_json_property},
    json_literal_reads::{Subject, expect_everywhere},
    namespace::Namespace,
    written_value::written_value,
};
use googletest::prelude::*;

/// The JSON of each `JsonProperty`: an empty array, a one-element array and an array of two objects.
const ARRAYS: [&str; 3] = ["[]", r#"[{"code": "a"}]"#, r#"[{"a": 1}, {"b": 2}]"#];

/// Pins: `JsonProperties` whose `json` is `[]`, `[{"code": "a"}]` and `[{"a": 1}, {"b": 2}]`, read with Retrieve Entity,
/// Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution, in the normalized, concise and `keyValues`
/// representations of an Entity and the normalized and `temporalValues` ones of a temporal evolution, under the Core
/// @context, a stored @context holding no feature the walk leaves to the processor and stored @contexts holding an
/// `@index` term, an `@nest` term and a term for the `GeoJSON` `coordinates` other than the Core one, answer 200 with each `json` as
/// written
/// Clause: 4.5.24.2, 5.5.7, 4.6.4
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9019_a_json_property_array_is_answered_as_written_under_every_context_and_representation() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Vec::new();
    for (index, json) in ARRAYS.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        create_json_property(&broker, &probe, json).await?;
        probes.push((probe, written_value(json.as_bytes())?));
    }
    for route in [Route::Core, Route::Walk, Route::Index, Route::Nest, Route::Coordinates] {
        let client = reader(&broker, &namespace, route, Terms::None).await?;
        for (probe, expected) in &probes {
            expect_everywhere(&client, probe, Subject::Json(&probe.attribute), expected, &format!("{route:?}")).await?;
        }
    }
    Ok(())
}
