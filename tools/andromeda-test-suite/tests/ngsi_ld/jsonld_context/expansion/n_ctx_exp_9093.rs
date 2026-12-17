//! A Property value written under a term for `hasValue` typed as an identifier or a vocabulary term is stored as a node
//! reference.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, Reads, under_core},
    namespace::Namespace,
};
use googletest::prelude::*;
use sonic_rs::json;

/// Pins: Create Entity with the value of a Property written as `"urn:x"` under a term for `hasValue` typed `@id`, as
/// `"urn:x"` under one typed `@vocab`, and as `"Celsius"` under one typed `@vocab`, under a body @context and under a
/// Link header naming a stored @context, answers 201, and Retrieve Entity under the Core @context and under the stored
/// @context that defines the term answers the node reference `{"id": "urn:x"}` for the first two and
/// `{"id": "https://uri.etsi.org/ngsi-ld/default-context/Celsius"}` for the third
/// Clause: 4.6.4, 5.5.1, 5.5.7, JSON-LD 1.1 API section 5.3.2 (Value Expansion)
///
/// Value Expansion makes a string under a term typed `@id` the node reference `{"@id": "urn:x"}`, and under a term typed
/// `@vocab` the node reference to the string expanded against the vocabulary mapping, which the Core @context sets to
/// `https://uri.etsi.org/ngsi-ld/default-context/`, so `"urn:x"`, an absolute IRI, stays as written and `"Celsius"`
/// becomes `https://uri.etsi.org/ngsi-ld/default-context/Celsius`. Compaction under the Core @context aliases `@id` to
/// `id`. The node reference keeps its content (clause 4.6.4) and its identifier is compared as an RFC 3986 URI with no
/// @context (clause 5.5.1), so it is answered as the URI stored although the prefix `ngsi-ld` the Core @context defines
/// for `https://uri.etsi.org/ngsi-ld/` begins it. The Core @context has absolute precedence in compaction (clause
/// 5.5.7), so the stored @context that defines the term answers the member under the Core key in the same shape.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9093_a_property_value_written_under_a_term_typed_as_an_identifier_is_stored_as_a_node_reference() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let core = under_core(&broker);
    let mut probes = Probes::new(&namespace);
    for (members, written, expected) in [
        (r#""@type": "@id""#, r#""urn:x""#, json!({"id": "urn:x"})),
        (r#""@type": "@vocab""#, r#""urn:x""#, json!({"id": "urn:x"})),
        (
            r#""@type": "@vocab""#,
            r#""Celsius""#,
            json!({"id": "https://uri.etsi.org/ngsi-ld/default-context/Celsius"}),
        ),
    ] {
        let writers = Aliasing::of(Core::HasValue, members).writers(&broker).await?;
        writers
            .expect_value_stored(&core, Reads::CoreAndAliasing, &mut probes, written, &expected)
            .await?;
    }
    Ok(())
}
