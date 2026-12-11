//! An array under a JSON literal term in a structured value is answered as written under every context.

use andromeda_test_suite::{
    broker,
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::{Probe, create_member},
    json_literal_reads::{Subject, expect_everywhere},
    namespace::Namespace,
    written_value::written_value,
};
use googletest::prelude::*;

/// The JSON of the member: an empty array, a one-element array, an array of an array and an array of two numbers.
const ARRAYS: [&str; 4] = ["[]", "[1]", "[[1, 2]]", "[1, 2]"];

/// Pins: Properties whose value is `{"settings": <array>}`, `settings` a term typed `@json` of the @context they are
/// written under, with the array `[]`, `[1]`, `[[1, 2]]` and `[1, 2]`, read with Retrieve Entity, Query Entities,
/// Retrieve Temporal Evolution and Query Temporal Evolution, in the normalized, concise and `keyValues` representations
/// of an Entity and the normalized and `temporalValues` ones of a temporal evolution, under stored @contexts that
/// define `settings` and hold nothing the walk leaves to the processor, an `@index` term, an `@nest` term and a term
/// for the `GeoJSON` `coordinates` other than the Core one, answer 200 with each array as written
/// Clause: 4.5.24.2, 5.5.7, 4.6.4
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9020_an_array_under_a_json_literal_term_in_a_structured_value_is_answered_as_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let writer = reader(&broker, &namespace, Route::Walk, Terms::Settings).await?;
    let mut probes = Vec::new();
    for (index, member) in ARRAYS.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        create_member(&writer, &probe, member).await?;
        probes.push((probe, written_value(member.as_bytes())?));
    }
    for route in [Route::Walk, Route::Index, Route::Nest, Route::Coordinates] {
        let client = reader(&broker, &namespace, route, Terms::Settings).await?;
        for (probe, expected) in &probes {
            let subject = Subject::Member {
                attribute: &probe.attribute,
                member: "settings",
            };
            expect_everywhere(&client, probe, subject, expected, &format!("{route:?}")).await?;
        }
    }
    Ok(())
}
