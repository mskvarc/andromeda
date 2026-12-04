//! An Attribute written under a term for `location` that the processor reads as a JSON literal or a list is refused.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, TERM, Written},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Create Entity with a `GeoProperty` written as the member of the Entity named by a term for `location` typed
/// `@json`, typed `@json` with the container `@set`, and with the container `@list` and `@graph`, under a body @context
/// and under a Link header naming a stored @context, answers 400 `BadRequestData`
/// Clause: 4.7, 5.2.7, 5.5.4, 5.5.7, JSON-LD 1.1 API Expansion Algorithm steps 13.6, 13.11 and 13.12
///
/// Under such a term the attribute's whole node is one JSON literal, a list or a graph, so the expanded Entity has no
/// `GeoProperty` and the member is no Attribute.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9105_an_attribute_written_under_a_term_for_location_read_as_a_json_literal_or_a_list_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Probes::new(&namespace);
    let geometry = r#"{"type": "GeoProperty", "value": {"type": "Point", "coordinates": [13.4, 52.5]}}"#;
    for members in [
        r#""@type": "@json""#,
        r#""@type": "@json", "@container": "@set""#,
        r#""@container": "@list""#,
        r#""@container": "@graph""#,
    ] {
        let writers = Aliasing::of(Core::Location, members).writers(&broker).await?;
        writers.expect_refused(&mut probes, Written::Member { name: TERM, text: geometry }).await?;
    }
    Ok(())
}
