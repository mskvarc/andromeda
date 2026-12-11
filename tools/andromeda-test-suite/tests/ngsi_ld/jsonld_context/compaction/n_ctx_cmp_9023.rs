//! An array under an alias of a JSON carrier with a set container is answered as under the Core @context.

use andromeda_test_suite::{
    broker,
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::{Probe, create_has_value, create_json_property},
    json_literal_reads::{Subject, expect_everywhere},
    namespace::Namespace,
    written_value::{object_of, written_value},
};
use googletest::prelude::*;

/// The JSON of each `JsonProperty`: arrays of objects, the only arrays `json` admits (clause 4.5.24.2).
const JSON_ARRAYS: [&str; 4] = ["[]", r#"[{"code": "a"}]"#, r#"[{"a": 1}, {"b": 2}]"#, r#"[{"a": [1, 2]}]"#];

/// The JSON of each value object.
const VALUE_ARRAYS: [&str; 5] = ["[]", "[1]", "[[1, 2]]", "[1, 2]", r#"[{"code": "a"}]"#];

/// Pins: `JsonProperties` whose `json` is an array and Properties whose value is `{"@type": "@json", "@value": <array>}`
/// with `[]`, `[1]`, `[[1, 2]]`, `[1, 2]` and `[{"code": "a"}]`, read with Retrieve Entity, Query Entities, Retrieve
/// Temporal Evolution and Query Temporal Evolution, in the normalized, concise and `keyValues` representations of an
/// Entity and the normalized and `temporalValues` ones of a temporal evolution, under a stored @context that aliases
/// `hasJSON` and `hasValue` by terms typed `@json` with an `@set` container and holds nothing the walk leaves to the
/// processor, and under one that adds an `@index` term, answer 200 with each `json` array as written and each value as
/// the value object `{"@value": <array>, "type": "@json"}`, as under the Core @context
/// Clause: 4.5.24.2, 5.5.7, 4.6.4, JSON-LD 1.1 API section 6.1.2
///
/// The Core @context has absolute precedence in compaction (clause 5.5.7), so a member whose IRI is that of a Core term
/// is answered under the Core key in the Core term's shape, whatever term the read's @context defines for the IRI.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9023_an_array_under_an_alias_of_a_json_carrier_with_a_set_container_is_answered_as_under_the_core_context() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut json_probes = Vec::new();
    for (index, json) in JSON_ARRAYS.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        create_json_property(&broker, &probe, json).await?;
        json_probes.push((probe, written_value(json.as_bytes())?));
    }
    let mut value_probes = Vec::new();
    for (index, literal) in VALUE_ARRAYS.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, JSON_ARRAYS.len() + index)?;
        create_has_value(&broker, &probe, literal).await?;
        value_probes.push((
            probe,
            object_of([("@value", written_value(literal.as_bytes())?), ("type", sonic_rs::Value::from("@json"))]),
        ));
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
