//! A timestamp, unit code or scope written under a term with a language map is stored as the string the map tags.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Place, Probes, Reads, TERM, Written, under_core},
    namespace::Namespace,
};
use googletest::prelude::*;
use serde_json::json;

/// The `observedAt` written in the map.
const OBSERVED: &str = "2020-01-01T00:00:00Z";

/// Pins: Create Entity with the `observedAt` of a Property written as `{"@none": "2020-01-01T00:00:00Z"}` and as
/// `{"fr": "2020-01-01T00:00:00Z"}`, its `unitCode` written as `{"@none": "CEL"}`, and the `scope` of the Entity written
/// as `{"@none": "/a/b"}`, each under a term with the container `@language`, under a body @context and under a Link
/// header naming a stored @context, answers 201, and Retrieve Entity under the Core @context and under the stored
/// @context that defines the term answers the string of the map: `"2020-01-01T00:00:00Z"`, `"CEL"` and `"/a/b"`
/// Clause: 4.8, 4.18, 5.2.4, 5.2.5, 5.5.7, JSON-LD 1.1 API Expansion Algorithm step 13.7
///
/// A language map under a term with the container `@language` expands each entry to a value object, tagged with the key
/// except for `@none`, so `{"@none": "CEL"}` expands to the string `"CEL"`. The string is the value the member holds, so
/// compaction under the Core @context writes it as itself. The Core @context has absolute precedence in compaction
/// (clause 5.5.7), so the stored @context that defines the term answers the member under the Core key in the same shape.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9108_a_string_member_written_under_a_term_with_a_language_map_is_stored_as_the_string_the_map_tags() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let core = under_core(&broker);
    let mut probes = Probes::new(&namespace);
    let observed_none = format!(r#"{{"type": "Property", "value": 1, "{TERM}": {{"@none": "{OBSERVED}"}}}}"#);
    let observed_fr = format!(r#"{{"type": "Property", "value": 1, "{TERM}": {{"fr": "{OBSERVED}"}}}}"#);
    let unit = format!(r#"{{"type": "Property", "value": 1, "{TERM}": {{"@none": "CEL"}}}}"#);
    for (term, written, place, expected) in [
        (Core::ObservedAt, Written::Attribute(&observed_none), Place::Attribute("observedAt"), OBSERVED),
        (Core::ObservedAt, Written::Attribute(&observed_fr), Place::Attribute("observedAt"), OBSERVED),
        (Core::UnitCode, Written::Attribute(&unit), Place::Attribute("unitCode"), "CEL"),
        (
            Core::Scope,
            Written::Member {
                name: TERM,
                text: r#"{"@none": "/a/b"}"#,
            },
            Place::Entity("scope"),
            "/a/b",
        ),
    ] {
        let writers = Aliasing::of(term, r#""@container": "@language""#).writers(&broker).await?;
        writers
            .expect_stored(&core, Reads::CoreAndAliasing, &mut probes, written, place, &json!(expected))
            .await?;
    }
    Ok(())
}
