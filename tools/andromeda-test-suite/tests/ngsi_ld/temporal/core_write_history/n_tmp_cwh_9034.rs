//! A JSON literal holding a scalar keeps its type in the instance Append and Update Entity Attributes record.

use andromeda_test_suite::{
    broker,
    json_literal_contexts::{Route, Terms, reader},
    json_literal_probes::{CoreWrite, Probe, write_core_value},
    json_literal_reads::{Subject, expect_everywhere},
    namespace::Namespace,
    written_value::written_value,
};
use googletest::prelude::*;
use sonic_rs::json;

/// The scalars each written as the JSON literal `{"@type": "@json", "@value": <scalar>}`.
const SCALARS: [&str; 4] = ["5", r#""text""#, "true", "null"];

/// Pins: Append Entity Attributes adding, and Update Entity Attributes replacing, a Property whose value is
/// `{"@type": "@json", "@value": <scalar>}` for `5`, `"text"`, `true` and `null` answer 204, and Retrieve Entity,
/// Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution, in the normalized, concise and `keyValues`
/// representations of an Entity and the normalized and `temporalValues` ones of a temporal evolution, answer 200 with
/// the value `{"@value": <scalar>, "type": "@json"}` under the Core @context
/// Clause: 4.5.7, 4.6.4, 5.6.2, 5.6.3, JSON-LD 1.1 section 4.2.2
#[gtest]
#[tokio::test]
async fn n_tmp_cwh_9034_a_json_literal_holding_a_scalar_keeps_its_type_in_the_instance_append_and_update_record() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Vec::new();
    for (offset, write) in [(0, CoreWrite::Append), (SCALARS.len(), CoreWrite::Update)] {
        for (index, scalar) in SCALARS.into_iter().enumerate() {
            let probe = Probe::numbered(&namespace, offset + index)?;
            write_core_value(&broker, &probe, write, &format!(r#"{{"@type": "@json", "@value": {scalar}}}"#)).await?;
            probes.push((probe, write, written_value(scalar.as_bytes())?));
        }
    }
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    for (probe, write, scalar) in &probes {
        let as_literal = json!({"@value": scalar, "type": "@json"});
        expect_everywhere(&core, probe, Subject::HasValue(&probe.attribute), &as_literal, &format!("{write:?}, {scalar}")).await?;
    }
    Ok(())
}
