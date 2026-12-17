//! A Relationship target or a dataset identifier written under a term typed as a vocabulary term is stored as the
//! vocabulary IRI.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Place, Probes, Reads, TERM, Written, under_core},
    namespace::Namespace,
};
use googletest::prelude::*;
use sonic_rs::json;

/// Pins: Create Entity with the `object` of a Relationship written as `"Building"` under a term for `hasObject` typed
/// `@vocab`, and the `datasetId` of a Property written as `"x"` under a term for `datasetId` typed `@vocab`, under a
/// body @context and under a Link header naming a stored @context, answers 201, and Retrieve Entity under the Core
/// @context and under the stored @context that defines the term answers the IRI that the vocabulary mapping gives each
/// string, `https://uri.etsi.org/ngsi-ld/default-context/Building` and `https://uri.etsi.org/ngsi-ld/default-context/x`
/// Clause: 5.2.5, 5.2.6, 5.5.1, 5.5.7, JSON-LD 1.1 API section 5.3.2 (Value Expansion)
///
/// Value Expansion makes a string under a term typed `@vocab` the node reference whose `@id` is the string expanded
/// against the vocabulary mapping, which the Core @context sets to `https://uri.etsi.org/ngsi-ld/default-context/`. An
/// `object` and a `datasetId` are identifiers, compared as RFC 3986 URIs with no @context (clause 5.5.1), so each is
/// answered as the URI stored although the prefix `ngsi-ld` the Core @context defines for
/// `https://uri.etsi.org/ngsi-ld/` begins it. The Core @context has absolute precedence in compaction (clause 5.5.7), so
/// the stored @context that defines the term answers the member under the Core key in the same shape.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9106_a_target_written_under_a_term_typed_as_a_vocabulary_term_is_stored_as_the_vocabulary_iri() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let core = under_core(&broker);
    let mut probes = Probes::new(&namespace);
    let relationship = format!(r#"{{"type": "Relationship", "{TERM}": "Building"}}"#);
    let property = format!(r#"{{"type": "Property", "value": 1, "{TERM}": "x"}}"#);
    for (term, node, member, expected) in [
        (
            Core::HasObject,
            relationship,
            "object",
            json!("https://uri.etsi.org/ngsi-ld/default-context/Building"),
        ),
        (Core::DatasetId, property, "datasetId", json!("https://uri.etsi.org/ngsi-ld/default-context/x")),
    ] {
        let writers = Aliasing::of(term, r#""@type": "@vocab""#).writers(&broker).await?;
        writers
            .expect_stored(
                &core,
                Reads::CoreAndAliasing,
                &mut probes,
                Written::Attribute(&node),
                Place::Attribute(member),
                &expected,
            )
            .await?;
    }
    Ok(())
}
