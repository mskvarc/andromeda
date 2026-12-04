//! A list of values, of targets or of coordinates written under a term without a list container is refused.

use andromeda_test_suite::{
    broker,
    core_term_alias::{Aliasing, Core, Probes, TERM, Written},
    namespace::Namespace,
};
use googletest::prelude::*;

/// Pins: Create Entity with the `valueList` of a `ListProperty` written as `[1, 2]`, the `objectList` of a
/// `ListRelationship` written as `[{"object": "urn:x"}, {"object": "urn:y"}]`, and the `coordinates` and the `bbox` of
/// the Point of a `GeoProperty` written as arrays, each under a term defined as the plain IRI of its core term, under a
/// body @context and under a Link header naming a stored @context, answers 400 `BadRequestData`
/// Clause: 4.7, 5.2.7, 5.2.36, 5.2.37, 5.5.4, 5.5.7, JSON-LD 1.1 API Expansion Algorithm step 13.11
///
/// Without the container `@list` an array under the term expands to a set, where each of these members holds an ordered
/// list (Table 5.2.36-1: "Ordered array of Property Values"; Table 5.2.37-1: "Ordered array of Relationship target
/// objects"), so the expanded document is not an NGSI-LD document.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9101_a_list_written_under_a_term_without_a_list_container_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut probes = Probes::new(&namespace);
    for (core, node) in [
        (Core::HasValueList, format!(r#"{{"type": "ListProperty", "{TERM}": [1, 2]}}"#)),
        (
            Core::HasObjectList,
            format!(r#"{{"type": "ListRelationship", "{TERM}": [{{"object": "urn:x"}}, {{"object": "urn:y"}}]}}"#),
        ),
        (
            Core::Coordinates,
            format!(r#"{{"type": "GeoProperty", "value": {{"type": "Point", "{TERM}": [1, 2]}}}}"#),
        ),
        (
            Core::Bbox,
            format!(r#"{{"type": "GeoProperty", "value": {{"type": "Point", "coordinates": [1, 2], "{TERM}": [1, 2, 1, 2]}}}}"#),
        ),
    ] {
        let writers = Aliasing::of(core, "").writers(&broker).await?;
        writers.expect_refused(&mut probes, Written::Attribute(&node)).await?;
    }
    Ok(())
}
