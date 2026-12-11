//! A JSON literal that is no array under a JSON literal term with a set container is answered in an array.

use andromeda_test_suite::{
    broker,
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::{Probe, create_member},
    json_literal_reads::{Subject, expect_everywhere},
    namespace::Namespace,
    written_value::written_value,
};
use googletest::prelude::*;

/// The JSON of the member: an object, a string and a number.
const LITERALS: [&str; 3] = [r#"{"a": 1}"#, r#""text""#, "5"];

/// Pins: Properties whose value is `{"settings": <literal>}`, `settings` a term typed `@json` with an `@set` container of
/// the @context they are written under, with the literal `{"a": 1}`, `"text"` and `5`, read with Retrieve Entity, Query
/// Entities, Retrieve Temporal Evolution and Query Temporal Evolution, in the normalized, concise and `keyValues`
/// representations of an Entity and the normalized and `temporalValues` ones of a temporal evolution, under a stored
/// @context that holds nothing the walk leaves to the processor and under one that adds an `@index` term, answer 200
/// with each literal as the one element of an array, as the JSON-LD 1.1 compaction of a value under a set container
/// writes it
/// Clause: 4.5.24.2, 5.5.7, 4.6.4, JSON-LD 1.1 API section 6.1.2
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9024_a_literal_that_is_no_array_under_a_json_literal_term_with_a_set_container_is_answered_in_an_array() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let writer = reader(&broker, &namespace, Route::Walk, Terms::SettingsSet).await?;
    let mut probes = Vec::new();
    for (index, member) in LITERALS.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        create_member(&writer, &probe, member).await?;
        probes.push((probe, sonic_rs::Value::from(vec![written_value(member.as_bytes())?])));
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
