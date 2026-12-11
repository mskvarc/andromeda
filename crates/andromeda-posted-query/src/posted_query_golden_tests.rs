//! Pins the bytes a posted query is digested from and the digest they name.

use crate::posted_query::{PostedQuery, PostedQueryKind};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{document_context::written_context_key, request_context::RequestContext};
use andromeda_ngsi_ld_model::query::body::Query;
use pretty_assertions::assert_eq;

fn observed(kind: PostedQueryKind, text: &str, context: RequestContext) -> [String; 3] {
    let posted = PostedQuery::new(kind, sonic_rs::from_str::<Query>(text).expect("a clause 5.2.23 Query"), context).expect("serialises");
    [
        String::from_utf8(sonic_rs::to_vec(posted.query()).expect("serialises")).expect("UTF-8"),
        written_context_key(posted.context()).to_string(),
        posted.digest().encode(),
    ]
}

#[test]
fn golden_posted_query_with_filter_geo_query_and_json_literal() {
    assert_eq!(
        observed(
            PostedQueryKind::Entities,
            r#"{"type":"Query","entities":[{"type":"Vehicle","idPattern":"urn:ngsi-ld:V:.*"}],"q":"speed>10;payload==\"x\"","geoQ":{"geometry":"Polygon","coordinates":[[[0,0],[1.50,0],[1,1],[0,0]]],"georel":"within"}}"#,
            RequestContext::Body(JsonLiteral::admit(r#"[{"speed":"https://example.com/speed","@base":"http://example.org/a/"}]"#).expect("a context")),
        ),
        [
            r#"{"type":"Query","entities":[{"idPattern":"urn:ngsi-ld:V:.*","type":"Vehicle"}],"q":"speed>10;payload==\"x\"","geoQ":{"georel":"within","geometry":"Polygon","coordinates":[[[0,0],[1.5,0],[1,1],[0,0]]]}}"#,
            r#"[{"speed":"https://example.com/speed","@base":"http://example.org/a/"},"https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"]"#,
            "ILo2MGS3Ee8aESw7d6B41g"
        ]
    );
}

#[test]
fn golden_posted_query_with_pick_and_omit() {
    assert_eq!(
        observed(
            PostedQueryKind::Temporal,
            r#"{"type":"Query","entities":[{"type":"A"}],"pick":["id","speed"],"omit":["brand"],"temporalQ":{"timerel":"after","timeAt":"2020-01-01T00:00:00Z"}}"#,
            RequestContext::Default,
        ),
        [
            r#"{"type":"Query","entities":[{"type":"A"}],"temporalQ":{"timeAt":"2020-01-01T00:00:00Z","timerel":"after"},"omit":["brand"],"pick":["id","speed"]}"#,
            r#"["https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"]"#,
            "BholIxi-gZCdxoLyrb6CxQ"
        ]
    );
}

#[test]
fn golden_posted_query_minimal() {
    assert_eq!(
        observed(PostedQueryKind::Entities, r#"{"type":"Query"}"#, RequestContext::Default),
        [
            r#"{"type":"Query"}"#,
            r#"["https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"]"#,
            "Hd_2kDrKpg61oIGJQmJVTg"
        ]
    );
}
