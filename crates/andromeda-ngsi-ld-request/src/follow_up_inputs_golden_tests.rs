//! Pins the bytes `FollowUpInputs::record` writes, which the Entity Map request fingerprint hashes.

use crate::{
    entity::GetEntityParams,
    follow_up_inputs::{ContextReference, FollowUpInputs},
    query::{entity::parameters::EntityQueryParameters, temporal::TemporalQueryParameters},
};
use pretty_assertions::assert_eq;

const CONTEXT: &str = r#"["https://example.org/context.jsonld","https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"]"#;

fn text(record: Vec<u8>) -> String {
    String::from_utf8(record).expect("a JSON record")
}

#[test]
fn golden_follow_up_inputs_of_an_entity_query() {
    let params = serde_urlencoded::from_str::<EntityQueryParameters>(
        "type=Vehicle&lang=fr,en&datasetId=urn:ngsi-ld:Dataset:b,urn:ngsi-ld:Dataset:a&expandValues=b,a&jsonKeys=c&pick=id,brand&omit=speed&join=inline&joinLevel=2&containedBy=urn:x:2,urn:x:1&splitEntities=true&geometryProperty=location&orderBy=brand",
    )
    .expect("a valid test fixture");
    assert_eq!(
        text(
            FollowUpInputs::of_entity_query(&params, ContextReference::new(CONTEXT))
                .record()
                .expect("writable")
        ),
        r#"{"context":"[\"https://example.org/context.jsonld\",\"https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld\"]","lang":"fr,en","dataset_id":["urn:ngsi-ld:Dataset:a","urn:ngsi-ld:Dataset:b"],"expand_values":["a","b"],"json_keys":["c"],"pick":[{"name":"brand","linked":[]},{"name":"id","linked":[]}],"omit":[{"name":"speed","linked":[]}],"join":"inline","join_level":2,"contained_by":["urn:x:1","urn:x:2"],"split_entities":true,"geometry_property":"location","ordering":{"collation":null,"orderBy":["brand"]},"last_n":null}"#
    );
}

#[test]
fn golden_follow_up_inputs_of_a_temporal_query_and_a_retrieval() {
    let temporal = serde_urlencoded::from_str::<TemporalQueryParameters>("type=Vehicle&timerel=before&timeAt=2030-01-01T00:00:00Z&lastN=2&lang=de")
        .expect("a valid test fixture");
    let retrieval = serde_urlencoded::from_str::<GetEntityParams>("").expect("a valid test fixture");
    assert_eq!(
        [
            text(
                FollowUpInputs::of_temporal(&temporal, ContextReference::new(CONTEXT))
                    .record()
                    .expect("writable")
            ),
            text(
                FollowUpInputs::of_entity_retrieval(&retrieval, ContextReference::new(CONTEXT))
                    .record()
                    .expect("writable")
            ),
        ],
        [
            r#"{"context":"[\"https://example.org/context.jsonld\",\"https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld\"]","lang":"de","dataset_id":[],"expand_values":[],"json_keys":[],"pick":[],"omit":[],"join":null,"join_level":null,"contained_by":[],"split_entities":null,"geometry_property":null,"ordering":{"collation":null,"orderBy":[]},"last_n":2}"#,
            r#"{"context":"[\"https://example.org/context.jsonld\",\"https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld\"]","lang":null,"dataset_id":[],"expand_values":[],"json_keys":[],"pick":[],"omit":[],"join":null,"join_level":null,"contained_by":[],"split_entities":null,"geometry_property":null,"ordering":null,"last_n":null}"#,
        ]
    );
}
