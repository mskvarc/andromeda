//! A create body holding millions of numbers under a term that redefines
//! `hasValue` costs the broker a bounded amount of memory on its way to the
//! entity value limit's refusal (clause 6.3.2).
//!
//! The body takes the route a create takes: the extractor admits its text, the
//! user `@context` is admitted, the body is decoded under it, and the bounded
//! expansion counts the entity before the JSON-LD processor would expand it.
//! An entity holds a member under a redefining term as written, so nothing
//! expands the numbers before the count refuses them.
//!
//! The measurement counts the allocations of the calling thread alone, so the
//! other tests of the binary do not disturb it; the route runs on a
//! current-thread runtime for that reason.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_http_extraction::{jsonld::JsonLd, request_decode_bounds::RequestDecodeBounds};
use andromeda_jsonld::{engine::processor::JsonLdEngine, user_context_admission::admit_user_context};
use andromeda_ngsi_ld_expansion::{entity_expansion::EntityExpansion, error::ExpansionError, normalization::Normalization};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::payload_budget::PayloadBudgetExceeded;
use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, FromRequest},
    http::{
        Request,
        header::{CONTENT_LENGTH, CONTENT_TYPE},
    },
};
use std::{convert::Infallible, fmt::Write, num::NonZeroUsize};
use tokio::runtime::Builder;
use tower::{Layer, ServiceExt, service_fn};

/// The default entity value limit.
const ENTITY_VALUES: usize = 1_000_000;

/// The numbers the Property `v` holds: under the default request value limit
/// of 4,000,000, far over the entity value limit.
const NUMBERS: usize = 3_900_000;

/// The route may peak this far above what was allocated before it: the
/// decoded entity, which holds the numbers as their text, and the count. The
/// processor's expansion of the numbers is about 1.9 GiB.
const PEAK_BUDGET: u64 = 256 * 1024 * 1024;

/// The default entity value limit.
const fn entity_limit() -> JsonValueLimit {
    JsonValueLimit::new(NonZeroUsize::new(ENTITY_VALUES).expect("a positive limit"))
}

/// An `application/ld+json` create body defining `held` for `hasValue` with a
/// `@list` container, and one Property `v` holding [`NUMBERS`] numbers under
/// it.
fn held_body() -> Bytes {
    let mut body = String::with_capacity(NUMBERS * 8 + 192);
    body.push_str(r#"{"@context":[{"held":{"@id":"https://uri.etsi.org/ngsi-ld/hasValue","@container":"@list"}}],"#);
    body.push_str(r#""id":"urn:ngsi-ld:Big:1","type":"Big","v":{"type":"Property","held":["#);
    for number in 0..NUMBERS {
        if number > 0 {
            body.push(',');
        }
        write!(body, "{number}").expect("a number is written");
    }
    body.push_str("]}}");
    Bytes::from(body)
}

#[test]
fn a_create_holding_millions_of_numbers_under_a_term_redefining_has_value_is_refused_before_the_processor_reads_them() {
    let runtime = Builder::new_current_thread().enable_all().build().expect("the runtime builds");
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
    let body = held_body();
    let mut request = Request::builder()
        .uri("/ngsi-ld/v1/entities")
        .header(CONTENT_TYPE, "application/ld+json")
        .header(CONTENT_LENGTH, body.len())
        .body(Body::from(body))
        .expect("the request builds");
    request.extensions_mut().insert(RequestDecodeBounds::new(
        GeometryPositionLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")),
        entity_limit(),
    ));
    let extraction = DefaultBodyLimit::disable().layer(service_fn(|request: Request<Body>| async move {
        Ok::<_, Infallible>(JsonLd::<Entity>::from_request(request, &()).await)
    }));
    let mut expanded = None;

    let measured = allocation_counter::measure(|| {
        expanded = Some(runtime.block_on(async {
            let Ok(extracted) = extraction.oneshot(request).await;
            let JsonLd { body, context } = extracted.unwrap_or_else(|rejection| panic!("the body is admitted, got {rejection:?}"));
            let context = admit_user_context(&engine, context).await.expect("the inline context is admitted");
            let entity = body
                .admitted(&context)
                .await
                .unwrap_or_else(|refusal| panic!("the body decodes, got {refusal:?}"));
            let expansion = EntityExpansion::prepare(&engine, &context)
                .await
                .expect("the context processes")
                .bounded_by(entity_limit());
            expansion.entity(&entity, Normalization::Entity).await.map(|_document| ())
        }));
    });

    let expanded = expanded.expect("the route ran");
    assert!(
        matches!(&expanded, Err(ExpansionError::PayloadBudget(PayloadBudgetExceeded::EntityJsonValues { limit })) if *limit == entity_limit()),
        "the entity value limit refuses the body, got {expanded:?}"
    );
    println!("refusing the held create peaked at {} bytes", measured.bytes_max);
    assert!(
        measured.bytes_max < PEAK_BUDGET,
        "refusing the held create peaked at {} bytes, over the {PEAK_BUDGET} byte budget",
        measured.bytes_max
    );
}
