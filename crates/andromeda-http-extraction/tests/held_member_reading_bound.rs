//! A Query or Subscription body holding millions of numbers under a term that
//! redefines a core term costs the broker a bounded amount of memory on its
//! way to the entity value limit's refusal (clause 6.3.2).
//!
//! The body takes the route the operation takes: the extractor admits its
//! text, the user `@context` is admitted, and the body is decoded under it.
//! The JSON-LD processor reads every member under a redefining term before
//! such a body is decoded, so the members are counted from their text first,
//! and the one past the limit is never handed to it.
//!
//! The measurement counts the allocations of the calling thread alone, so the
//! other tests of the binary do not disturb it; the route runs on a
//! current-thread runtime for that reason.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_http_extraction::{jsonld::JsonLd, request_decode_bounds::RequestDecodeBounds};
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_jsonld::{engine::processor::JsonLdEngine, user_context_admission::admit_user_context};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::{query::body::Query, request_body::RequestBody, subscription_request::SubscriptionRequest};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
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

/// The numbers the held member holds: under the default request value limit
/// of 4,000,000, far over the entity value limit.
const NUMBERS: usize = 3_900_000;

/// The route may peak this far above what was allocated before it: the
/// body's text, the member found in it and its count. The processor's reading
/// of the numbers is about 1.9 GiB.
const PEAK_BUDGET: u64 = 256 * 1024 * 1024;

/// The default entity value limit.
const fn entity_limit() -> JsonValueLimit {
    JsonValueLimit::new(NonZeroUsize::new(ENTITY_VALUES).expect("a positive limit"))
}

/// An `application/ld+json` body defining `held` for the core term `core`
/// with a `@list` container, written as `prefix`, then `held` holding
/// [`NUMBERS`] numbers, then `}`.
fn held_body(core: &str, prefix: &str) -> Bytes {
    let mut body = String::with_capacity(NUMBERS * 8 + 256);
    write!(
        body,
        r#"{{"@context":[{{"held":{{"@id":"https://uri.etsi.org/ngsi-ld/{core}","@container":"@list"}}}}],"#
    )
    .expect("the context is written");
    body.push_str(prefix);
    body.push_str(r#""held":["#);
    for number in 0..NUMBERS {
        if number > 0 {
            body.push(',');
        }
        write!(body, "{number}").expect("a number is written");
    }
    body.push_str("]}");
    Bytes::from(body)
}

/// The refusal of `body`, sent to `uri` and read as a `T` under the default
/// entity value limit, and the most bytes the route held above what was
/// allocated before it.
fn refusal_peak<T: RequestBody + Send + 'static>(uri: &str, body: Bytes) -> (ProblemResponse, u64) {
    let runtime = Builder::new_current_thread().enable_all().build().expect("the runtime builds");
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
    let mut request = Request::builder()
        .uri(uri)
        .header(CONTENT_TYPE, "application/ld+json")
        .header(CONTENT_LENGTH, body.len())
        .body(Body::from(body))
        .expect("the request builds");
    request.extensions_mut().insert(RequestDecodeBounds::new(
        GeometryPositionLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")),
        entity_limit(),
    ));
    let extraction = DefaultBodyLimit::disable().layer(service_fn(|request: Request<Body>| async move {
        Ok::<_, Infallible>(JsonLd::<T>::from_request(request, &()).await)
    }));
    let mut read = None;
    let measured = allocation_counter::measure(|| {
        read = Some(runtime.block_on(async {
            let Ok(extracted) = extraction.oneshot(request).await;
            let JsonLd { body, context } = extracted.expect("the body is admitted");
            let context = admit_user_context(&engine, context).await.expect("the inline context is admitted");
            body.admitted(&context).await.map(drop)
        }));
    });
    let refusal = read
        .expect("the route ran")
        .expect_err("the member past the entity value limit refuses the body");
    (refusal, measured.bytes_max)
}

/// Assert that `refusal` is the 413 naming the entity value limit, reached
/// within [`PEAK_BUDGET`].
fn assert_refused_within_budget(operation: &str, refusal: &ProblemResponse, peak: u64) {
    pretty_assertions::assert_eq!(refusal.problem().error_type(), NgsiLdErrorType::RequestEntityTooLarge);
    assert!(
        refusal.problem().detail().contains(&ENTITY_VALUES.to_string()),
        "the detail hides the limit: {}",
        refusal.problem().detail()
    );
    println!("refusing the held {operation} peaked at {peak} bytes");
    assert!(
        peak < PEAK_BUDGET,
        "refusing the held {operation} peaked at {peak} bytes, over the {PEAK_BUDGET} byte budget"
    );
}

#[test]
fn a_query_holding_millions_of_numbers_under_a_term_redefining_attrs_is_refused_before_the_processor_reads_them() {
    let (refusal, peak) = refusal_peak::<Query>("/ngsi-ld/v1/entityOperations/query", held_body("attrs", r#""type":"Query","#));
    assert_refused_within_budget("query", &refusal, peak);
}

#[test]
fn a_subscription_holding_millions_of_numbers_under_a_term_redefining_watched_attributes_is_refused_before_the_processor_reads_them() {
    let prefix = r#""type":"Subscription","notification":{"endpoint":{"uri":"http://example.org/notify"}},"#;
    let (refusal, peak) = refusal_peak::<SubscriptionRequest>("/ngsi-ld/v1/subscriptions", held_body("watchedAttributes", prefix));
    assert_refused_within_budget("subscription", &refusal, peak);
}
