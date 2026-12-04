//! A JSON literal that is no array under an alias of a JSON carrier with a set container is answered in an array.

use andromeda_test_suite::{
    broker,
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::{Probe, create_has_value, create_json_property},
    json_literal_reads::{Subject, expect_everywhere},
    namespace::Namespace,
};
use googletest::prelude::*;

/// The JSON of the `JsonProperty`: an object, the only `json` that is no array (clause 4.5.24.2).
const JSON_LITERALS: [&str; 1] = [r#"{"a": 1}"#];

/// The JSON of the value object: an object.
const VALUE_LITERALS: [&str; 1] = [r#"{"a": 1}"#];

/// The literal `text` as the one element of an array.
fn in_an_array(text: &str) -> Result<serde_json::Value> {
    Ok(serde_json::Value::Array(vec![serde_json::from_str(text)?]))
}

/// Pins: a `JsonProperty` whose `json` is `{"a": 1}` and a Property whose value is `{"@type": "@json", "@value":
/// {"a": 1}}`, read with Retrieve Entity, Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution, in
/// the normalized, concise and `keyValues` representations of an Entity and the normalized and `temporalValues` ones
/// of a temporal evolution, under a stored @context that aliases `hasJSON` and `hasValue` by terms typed `@json` with
/// an `@set` container and holds nothing the walk leaves to the processor, and under one that adds an `@index` term,
/// answer 200 with each literal as the one element of an array, as the JSON-LD 1.1 compaction of a value under a set
/// container writes it
/// Clause: 4.5.24.2, 5.5.7, 4.6.4, JSON-LD 1.1 API section 6.1.2
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9025_a_literal_that_is_no_array_under_an_alias_of_a_json_carrier_with_a_set_container_is_answered_in_an_array() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut json_probes = Vec::new();
    for (index, json) in JSON_LITERALS.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        create_json_property(&broker, &probe, json).await?;
        json_probes.push((probe, in_an_array(json)?));
    }
    let mut value_probes = Vec::new();
    for (index, literal) in VALUE_LITERALS.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, JSON_LITERALS.len() + index)?;
        create_has_value(&broker, &probe, literal).await?;
        value_probes.push((probe, in_an_array(literal)?));
    }
    for route in [Route::Walk, Route::Index] {
        let client = reader(&broker, &namespace, route, Terms::SetAliases).await?;
        for (probe, expected) in &json_probes {
            expect_everywhere(&client, probe, Subject::Json(&probe.attribute), expected, &format!("{route:?}, json")).await?;
        }
        for (probe, expected) in &value_probes {
            expect_everywhere(&client, probe, Subject::HasValue(&probe.attribute), expected, &format!("{route:?}, value")).await?;
        }
    }
    Ok(())
}
