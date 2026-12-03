//! How long one NGSI-LD request body takes from its bytes to its typed model.
//!
//! Every write on the JSON-LD path is admitted from its text (its values
//! counted against the request limit, its numbers and strings checked, its
//! top-level `@context` read and an embedded one looked for) and then decoded
//! into its model under the admitted context. These measure that whole path for
//! one Entity of twenty Attributes, the shape of a common create, for one
//! Entity whose `location` is a `LineString` of ten thousand positions, where
//! the cost of reading the text dominates, and for one Entity whose
//! `ListRelationship` names a thousand targets, its `objectList` decoded as one
//! typed member of a thousand entries. The request carries the limits the
//! HTTP stack publishes by default, so every pass a served request runs is
//! counted.

use andromeda_http_extraction::{jsonld::JsonLd, request_decode_bounds::RequestDecodeBounds, request_json_value_limit::RequestJsonValueLimit};
use andromeda_http_response::{extraction_rejection::ExtractorRejection, problem_response::ProblemResponse};
use andromeda_jsonld::user_context_admission::AdmittedContext;
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use axum::{
    body::{Body, Bytes},
    extract::FromRequest,
    http::{
        self,
        Request,
        header::{CONTENT_LENGTH, CONTENT_TYPE},
    },
};
use criterion::Criterion;
use std::{hint::black_box, io, num::NonZeroUsize};
use tokio::runtime::{Builder, Runtime};

/// The default `max_json_values` of the request limits.
const JSON_VALUES: NonZeroUsize = NonZeroUsize::MIN.saturating_add(3_999_999);

/// The default `max_geometry_positions` and `max_entity_json_values` of the
/// request limits.
const ENTITY_BOUND: NonZeroUsize = NonZeroUsize::MIN.saturating_add(999_999);

/// Why the benchmark could not be set up.
#[derive(Debug, thiserror::Error)]
enum SetupError {
    /// The request cannot be built.
    #[error("the request cannot be built")]
    Request(#[from] http::Error),
    /// The runtime the extraction awaits on cannot be built.
    #[error("the runtime cannot be built")]
    Runtime(#[from] io::Error),
    /// The body is refused before it is decoded.
    #[error("the body is refused")]
    Refused(ExtractorRejection),
    /// The body does not decode as an Entity.
    #[error("the body does not decode")]
    Undecodable(ProblemResponse),
}

/// An Entity of twenty Attributes: Properties of numbers, strings and
/// structured values, sub-Properties, Relationships and a Point.
fn twenty_attributes() -> Bytes {
    let speeds = (0..6).map(|index| format!(r#""speed{index}":{{"type":"Property","value":{index}.5,"unitCode":"KMH","observedAt":"2026-11-29T10:00:00Z"}}"#));
    let names =
        (0..5).map(|index| format!(r#""name{index}":{{"type":"Property","value":"vehicle name {index}","accuracy":{{"type":"Property","value":0.9}}}}"#));
    let shapes = (0..4).map(|index| format!(r#""shape{index}":{{"type":"Property","value":{{"width":1.8,"length":4.5,"axles":[1,2],"tags":["a","b"]}}}}"#));
    let owners = (0..4).map(|index| format!(r#""owner{index}":{{"type":"Relationship","object":"urn:ngsi-ld:Person:{index}"}}"#));
    let attributes: Vec<String> = speeds.chain(names).chain(shapes).chain(owners).collect();
    Bytes::from(format!(
        r#"{{"id":"urn:ngsi-ld:Vehicle:bench-1","type":"Vehicle",{},"location":{{"type":"GeoProperty","value":{{"type":"Point","coordinates":[17.1077,48.1486]}}}},"@context":"https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"}}"#,
        attributes.join(",")
    ))
}

/// An Entity whose `location` is a `LineString` of `positions` positions.
fn line_string(positions: usize) -> Bytes {
    let coordinates: Vec<String> = (0..positions).map(|index| format!("[17.{index:06},48.{index:06}]")).collect();
    Bytes::from(format!(
        r#"{{"id":"urn:ngsi-ld:Road:bench-1","type":"Road","location":{{"type":"GeoProperty","value":{{"type":"LineString","coordinates":[{}]}}}},"@context":"https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"}}"#,
        coordinates.join(",")
    ))
}

/// An Entity whose `route` is a `ListRelationship` of `entries` targets, each
/// written as the clause 4.5.22.2 Relationship Object `{"object": uri}`.
fn object_list(entries: usize) -> Bytes {
    let targets: Vec<String> = (0..entries).map(|index| format!(r#"{{"object":"urn:ngsi-ld:Stop:{index}"}}"#)).collect();
    Bytes::from(format!(
        r#"{{"id":"urn:ngsi-ld:Route:bench-1","type":"Route","route":{{"type":"ListRelationship","objectList":[{}]}},"@context":"https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"}}"#,
        targets.join(",")
    ))
}

/// A Create Entity request carrying `body` and the limits the HTTP stack
/// publishes.
fn create_request(body: &Bytes) -> Result<Request<Body>, http::Error> {
    let mut request = Request::post("/ngsi-ld/v1/entities")
        .header(CONTENT_TYPE, "application/ld+json")
        .header(CONTENT_LENGTH, body.len())
        .body(Body::from(body.clone()))?;
    let extensions = request.extensions_mut();
    extensions.insert(RequestJsonValueLimit::new(JsonValueLimit::new(JSON_VALUES)));
    extensions.insert(RequestDecodeBounds::new(
        GeometryPositionLimit::new(ENTITY_BOUND),
        JsonValueLimit::new(ENTITY_BOUND),
    ));
    Ok(request)
}

/// Admit and decode `body` as the Entity of a Create Entity request.
async fn decoded(body: &Bytes, context: &AdmittedContext) -> Result<Entity, SetupError> {
    let JsonLd { body, .. } = JsonLd::<Entity>::from_request(create_request(body)?, &()).await.map_err(SetupError::Refused)?;
    body.admitted(context).await.map_err(SetupError::Undecodable)
}

/// The whole path of each body, once each body was found to decode.
fn bench_entity_bodies(criterion: &mut Criterion, runtime: &Runtime) -> Result<(), SetupError> {
    let context = AdmittedContext::core_only();
    let mut group = criterion.benchmark_group("request_body");
    for (name, body) in [
        ("twenty_attributes", twenty_attributes()),
        ("line_string_10000", line_string(10_000)),
        ("object_list_1000", object_list(1_000)),
    ] {
        runtime.block_on(decoded(&body, &context))?;
        group.bench_function(name, |bencher| bencher.iter(|| runtime.block_on(decoded(black_box(&body), &context))));
    }
    group.finish();
    Ok(())
}

/// Run every benchmark, or fail with the reason a body cannot be set up.
fn main() -> Result<(), SetupError> {
    let runtime = Builder::new_current_thread().build()?;
    let mut criterion = Criterion::default().configure_from_args();
    bench_entity_bodies(&mut criterion, &runtime)?;
    criterion.final_summary();
    Ok(())
}
