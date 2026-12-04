//! A Relationship target or a dataset identifier written under a term with an identifier map is stored as the key of the
//! map.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Place, Probes, Reads, TERM, Written, under_core},
    namespace::Namespace,
};
use googletest::prelude::*;
use serde_json::json;

/// Pins: Create Entity with the `object` of a Relationship written as `{"urn:a": {}}` under a term for `hasObject` with
/// the container `@id`, the `datasetId` of a Property written as `{"urn:a": {}}` under a term for `datasetId` with the
/// container `@id`, and the `object` written as `{"@none": {"@id": "urn:x"}}` under a term for `hasObject` with the
/// container `@index`, under a body @context and under a Link header naming a stored @context, answers 201, and Retrieve
/// Entity under the Core @context and under the stored @context that defines the term answers `urn:a`, `urn:a` and
/// `urn:x`
/// Clause: 5.2.5, 5.2.6, 5.5.7, JSON-LD 1.1 API Expansion Algorithm step 13.8
///
/// A map under a term with the container `@id` gives each of its node values the key as `@id`, so `{"urn:a": {}}`
/// expands to the node reference `{"@id": "urn:a"}`. A map under a term with the container `@index` whose key is `@none`
/// adds no index, so `{"@none": {"@id": "urn:x"}}` expands to the node reference `{"@id": "urn:x"}`. Compaction under the
/// Core @context writes the identifier of a node reference under `object` and `datasetId`, both typed `@id` there. The
/// Core @context has absolute precedence in compaction (clause 5.5.7), so the stored @context that defines the term
/// answers the member under the Core key in the same shape.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9107_a_target_written_under_a_term_with_an_identifier_map_is_stored_as_the_key_of_the_map() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let core = under_core(&broker);
    let mut probes = Probes::new(&namespace);
    for (term, members, node, member, expected) in [
        (
            Core::HasObject,
            r#""@container": "@id""#,
            format!(r#"{{"type": "Relationship", "{TERM}": {{"urn:a": {{}}}}}}"#),
            "object",
            "urn:a",
        ),
        (
            Core::DatasetId,
            r#""@container": "@id""#,
            format!(r#"{{"type": "Property", "value": 1, "{TERM}": {{"urn:a": {{}}}}}}"#),
            "datasetId",
            "urn:a",
        ),
        (
            Core::HasObject,
            r#""@container": "@index""#,
            format!(r#"{{"type": "Relationship", "{TERM}": {{"@none": {{"@id": "urn:x"}}}}}}"#),
            "object",
            "urn:x",
        ),
    ] {
        let writers = Aliasing::of(term, members).writers(&broker).await?;
        writers
            .expect_stored(
                &core,
                Reads::CoreAndAliasing,
                &mut probes,
                Written::Attribute(&node),
                Place::Attribute(member),
                &json!(expected),
            )
            .await?;
    }
    Ok(())
}
