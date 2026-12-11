//! An array under a JSON literal term with a set container is answered as written.

use andromeda_test_suite::{
    broker,
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::{Probe, create_member},
    json_literal_reads::{Subject, expect_everywhere},
    namespace::Namespace,
    written_value::written_value,
};
use googletest::prelude::*;

/// The JSON of the member: an empty array, a one-element array, an array of two numbers and an array of an array.
const ARRAYS: [&str; 4] = ["[]", "[1]", "[1, 2]", "[[1, 2]]"];

/// Pins: Properties whose value is `{"settings": <array>}`, `settings` a term typed `@json` with an `@set` container of
/// the @context they are written under, with the array `[]`, `[1]`, `[1, 2]` and `[[1, 2]]`, read with Retrieve Entity,
/// Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution, in the normalized, concise and `keyValues`
/// representations of an Entity and the normalized and `temporalValues` ones of a temporal evolution, under a stored
/// @context that holds nothing the walk leaves to the processor and under one that adds an `@index` term, answer 200
/// with each array as written, as the JSON-LD 1.1 compaction of a JSON literal under a set container writes an array
/// Clause: 4.5.24.2, 5.5.7, 4.6.4, JSON-LD 1.1 API section 6.1.2
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9022_an_array_under_a_json_literal_term_with_a_set_container_is_answered_as_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let writer = reader(&broker, &namespace, Route::Walk, Terms::SettingsSet).await?;
    let mut probes = Vec::new();
    for (index, member) in ARRAYS.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        create_member(&writer, &probe, member).await?;
        probes.push((probe, written_value(member.as_bytes())?));
    }
    for route in [Route::Walk, Route::Index] {
        let client = reader(&broker, &namespace, route, Terms::SettingsSet).await?;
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
