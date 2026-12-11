//! A JSON literal holding a scalar keeps its type in the instance Create Entity records.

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

/// The scalars each written as a plain Property value.
const PLAIN: [&str; 2] = ["5", r#""text""#];

/// Pins: Create Entity with Properties whose value is `{"@type": "@json", "@value": <scalar>}` for `5`, `"text"`,
/// `true` and `null`, read with Retrieve Entity, Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution, in the
/// normalized, concise and `keyValues` representations of an Entity and the normalized and `temporalValues` ones of a
/// temporal evolution, answers 200 with the value `{"@value": <scalar>, "type": "@json"}` under the Core @context, under
/// a stored @context aliasing `hasValue` by a term typed `@json` and under one whose alias also has an `@set`
/// container, and Properties whose value is the plain `5` and the plain `"text"` answer that plain value in every read
/// under the Core @context
/// Clause: 4.5.7, 4.6.4, 5.5.7, JSON-LD 1.1 section 4.2.2
///
/// The Core @context has absolute precedence in compaction (clause 5.5.7), so a member whose IRI is that of a Core term
/// is answered under the Core key in the Core term's shape, whatever term the read's @context defines for the IRI.
#[gtest]
#[tokio::test]
async fn n_tmp_cwh_9033_a_json_literal_holding_a_scalar_keeps_its_type_in_the_instance_create_entity_records() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut literals = Vec::new();
    for (index, scalar) in SCALARS.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        write_core_value(&broker, &probe, CoreWrite::Create, &format!(r#"{{"@type": "@json", "@value": {scalar}}}"#)).await?;
        literals.push((probe, written_value(scalar.as_bytes())?));
    }
    let mut plain = Vec::new();
    for (index, scalar) in PLAIN.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, SCALARS.len() + index)?;
        write_core_value(&broker, &probe, CoreWrite::Create, scalar).await?;
        plain.push((probe, written_value(scalar.as_bytes())?));
    }
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    let aliased = reader(&broker, &namespace, Route::Walk, Terms::HasValue).await?;
    let aliased_set = reader(&broker, &namespace, Route::Walk, Terms::SetAliases).await?;
    let readers = [("core", &core), ("alias", &aliased), ("set alias", &aliased_set)];
    for (probe, scalar) in &literals {
        let as_literal = json!({"@value": scalar, "type": "@json"});
        for (label, client) in readers {
            expect_everywhere(client, probe, Subject::HasValue(&probe.attribute), &as_literal, &format!("{label}, {scalar}")).await?;
        }
    }
    for (probe, scalar) in &plain {
        expect_everywhere(&core, probe, Subject::HasValue(&probe.attribute), scalar, &format!("plain, {scalar}")).await?;
    }
    Ok(())
}
