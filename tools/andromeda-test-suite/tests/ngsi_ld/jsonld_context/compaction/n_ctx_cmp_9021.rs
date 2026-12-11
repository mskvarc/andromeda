//! An array written as a JSON value object is answered as the Core @context answers it under every context.

use andromeda_test_suite::{
    broker,
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::{Probe, create_has_value},
    json_literal_reads::{Subject, expect_everywhere},
    namespace::Namespace,
    written_value::{object_of, written_value},
};
use googletest::prelude::*;

/// The JSON of the value object: an empty array, a one-element array, an array of an array and an array of two numbers.
const ARRAYS: [&str; 4] = ["[]", "[1]", "[[1, 2]]", "[1, 2]"];

/// Pins: Properties whose value is `{"@type": "@json", "@value": <array>}` with the array `[]`, `[1]`, `[[1, 2]]` and
/// `[1, 2]`, read with Retrieve Entity, Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution, in the
/// normalized, concise and `keyValues` representations of an Entity and the normalized and `temporalValues` ones of a
/// temporal evolution, under stored @contexts that give `hasValue` a term typed `@json` and hold nothing the walk
/// leaves to the processor, an `@index` term, an `@nest` term and a term for the `GeoJSON` `coordinates` other than the Core one,
/// answer 200 with each array as the value object `{"@value": <array>, "type": "@json"}`, as under the Core @context
/// Clause: 4.5.24.2, 5.5.7, 4.6.4
///
/// The Core @context has absolute precedence in compaction (clause 5.5.7), so a member whose IRI is that of a Core term
/// is answered under the Core key in the Core term's shape, whatever term the read's @context defines for the IRI.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9021_an_array_written_as_a_json_value_object_is_answered_as_the_core_context_answers_it_under_every_context() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Vec::new();
    for (index, literal) in ARRAYS.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        create_has_value(&broker, &probe, literal).await?;
        probes.push((
            probe,
            object_of([("@value", written_value(literal.as_bytes())?), ("type", sonic_rs::Value::from("@json"))]),
        ));
    }
    for route in [Route::Walk, Route::Index, Route::Nest, Route::Coordinates] {
        let client = reader(&broker, &namespace, route, Terms::HasValue).await?;
        for (probe, expected) in &probes {
            expect_everywhere(&client, probe, Subject::HasValue(&probe.attribute), expected, &format!("{route:?}")).await?;
        }
    }
    Ok(())
}
