//! A Property value written under a term for `hasValue` with a language, identifier or type map keeps the keys of the map.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, Reads, Written, property, under_core},
    namespace::Namespace,
};
use googletest::prelude::*;
use serde_json::json;

/// Pins: Create Entity with the value of a Property written as a one-entry map under a term for `hasValue` with the
/// container `@language`, `@id` or `@type`, under a body @context and under a Link header naming a stored @context,
/// answers 201, and Retrieve Entity under the Core @context and under the stored @context that defines the term answers
/// the value that the map's key gives: the language of a string, the `id` of a node, and the `type` of a node reference;
/// and Create Entity with the value `{"k1": 1, "k2": 2}` under the term with the container `@language` answers 400
/// `BadRequestData`
/// Clause: 4.6.4, 5.5.4, 5.5.7, JSON-LD 1.1 API Expansion Algorithm steps 13.7 and 13.8
///
/// - `@language`: `{"fr": "bonjour"}` expands to the value object `{"@value": "bonjour", "@language": "fr"}`, and a
///   language map whose entries are not strings is an invalid language map value.
/// - `@id`: `{"urn:a": {"https://example.org/p": 1}}` expands to the node whose `@id` is `urn:a`, which compaction writes
///   as `{"id": "urn:a", "https://example.org/p": 1}`.
/// - `@type`: `{"https://example.org/T": "urn:a"}` expands to the node reference `{"@id": "urn:a", "@type":
///   "https://example.org/T"}`, which compaction writes as `{"id": "urn:a", "type": "https://example.org/T"}`.
///
/// The Core @context has absolute precedence in compaction (clause 5.5.7), so the stored @context that defines the term
/// answers the member under the Core key in the same shape.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9096_a_property_value_written_under_a_term_with_a_map_container_keeps_the_keys_of_the_map() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let core = under_core(&broker);
    let mut probes = Probes::new(&namespace);
    for (members, written, expected) in [
        (
            r#""@container": "@language""#,
            r#"{"fr": "bonjour"}"#,
            json!({"@value": "bonjour", "@language": "fr"}),
        ),
        (
            r#""@container": "@id""#,
            r#"{"urn:a": {"https://example.org/p": 1}}"#,
            json!({"id": "urn:a", "https://example.org/p": 1}),
        ),
        (
            r#""@container": "@type""#,
            r#"{"https://example.org/T": "urn:a"}"#,
            json!({"id": "urn:a", "type": "https://example.org/T"}),
        ),
    ] {
        let writers = Aliasing::of(Core::HasValue, members).writers(&broker).await?;
        writers
            .expect_value_stored(&core, Reads::CoreAndAliasing, &mut probes, written, &expected)
            .await?;
    }
    let writers = Aliasing::of(Core::HasValue, r#""@container": "@language""#).writers(&broker).await?;
    writers
        .expect_refused(&mut probes, Written::Attribute(&property(r#"{"k1": 1, "k2": 2}"#)))
        .await?;
    Ok(())
}
