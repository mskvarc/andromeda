//! A create body that would have the JSON-LD processor expand millions of
//! values costs the broker a bounded amount of memory on its way to the
//! refusal of the entity value or the position limit (clause 6.3.2): numbers
//! under a term that redefines `hasValue` or `unitCode`, numbers in a
//! `location` held under a term that redefines it, a geometry of over a
//! million positions held under a term that redefines `hasValue`, an inline
//! entity, and lists a `@list` term makes in a value the typed walk declines.
//!
//! The body takes the route a create takes: the extractor admits its text, the
//! user `@context` is admitted, the body is decoded under it, and the bounded
//! expansion counts the entity before the JSON-LD processor would expand it.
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
use andromeda_ngsi_ld_representation::payload_budget::{GeometryOwner, PayloadBudgetExceeded};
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

/// An `application/ld+json` create body: `head`, then [`NUMBERS`] numbers,
/// then `tail`.
fn numbers_body(head: &str, tail: &str) -> Bytes {
    let mut body = String::with_capacity(NUMBERS * 8 + 256);
    body.push_str(head);
    for number in 0..NUMBERS {
        if number > 0 {
            body.push(',');
        }
        write!(body, "{number}").expect("a number is written");
    }
    body.push_str(tail);
    Bytes::from(body)
}

/// A create body defining `held` for `hasValue` with a `@list` container,
/// and one Property `v` holding [`NUMBERS`] numbers under it.
fn held_body() -> Bytes {
    numbers_body(
        r#"{"@context":[{"held":{"@id":"https://uri.etsi.org/ngsi-ld/hasValue","@container":"@list"}}],"id":"urn:ngsi-ld:Big:1","type":"Big","v":{"type":"Property","held":["#,
        "]}}",
    )
}

/// A create body defining `loc` for `location` typed `@id`, and the location
/// under it, whose sub-attribute `note` holds [`NUMBERS`] numbers.
fn held_location_body() -> Bytes {
    numbers_body(
        r#"{"@context":[{"loc":{"@id":"https://uri.etsi.org/ngsi-ld/location","@type":"@id"}}],"id":"urn:ngsi-ld:Big:1","type":"Big","loc":{"type":"GeoProperty","value":{"type":"Point","coordinates":[0,0]},"note":{"type":"Property","value":["#,
        "]}}}",
    )
}

/// A create body defining `uc` for `unitCode` with a `@list` container, and
/// one Property `v` holding [`NUMBERS`] codes under it.
fn held_unit_code_body() -> Bytes {
    numbers_body(
        r#"{"@context":[{"uc":{"@id":"https://uri.etsi.org/ngsi-ld/unitCode","@container":"@list"}}],"id":"urn:ngsi-ld:Big:1","type":"Big","v":{"type":"Property","value":1,"uc":["#,
        "]}}",
    )
}

#[test]
fn a_create_holding_millions_of_numbers_under_a_term_redefining_has_value_is_refused_before_the_processor_reads_them() {
    assert_refused_within_budget("held create", held_body(), &values_refusal());
}

#[test]
fn a_create_whose_location_held_under_a_redefining_term_holds_millions_of_numbers_is_refused_before_the_processor_reads_them() {
    assert_refused_within_budget("held location create", held_location_body(), &values_refusal());
}

#[test]
fn a_create_holding_millions_of_unit_codes_under_a_list_term_is_refused_before_the_processor_reads_them() {
    assert_refused_within_budget("held unit code create", held_unit_code_body(), &values_refusal());
}

/// The positions the held geometry holds: past the default position limit.
const POSITIONS: usize = 1_200_000;

/// The default position limit.
const fn position_limit() -> GeometryPositionLimit {
    GeometryPositionLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit"))
}

/// A create body defining `g` for `hasValue` typed `@id`, and the
/// `GeoProperty` `zone` holding a `MultiPoint` of [`POSITIONS`] positions
/// under it.
fn held_geometry_body() -> Bytes {
    let mut body = String::with_capacity(POSITIONS * 12 + 256);
    body.push_str(r#"{"@context":[{"g":{"@id":"https://uri.etsi.org/ngsi-ld/hasValue","@type":"@id"}}],"id":"urn:ngsi-ld:Big:1","type":"Big","zone":{"type":"GeoProperty","g":{"type":"MultiPoint","coordinates":["#);
    for position in 0..POSITIONS {
        if position > 0 {
            body.push(',');
        }
        write!(body, "[{},0]", position % 180).expect("a position is written");
    }
    body.push_str("]}}}");
    Bytes::from(body)
}

#[test]
fn a_create_holding_a_geometry_past_the_position_limit_under_a_term_redefining_has_value_is_refused_before_the_processor_reads_it() {
    let refusal = PayloadBudgetExceeded::GeometryPositions {
        owner: GeometryOwner::Attribute("zone".parse().expect("an attribute name")),
        limit: position_limit(),
    };
    assert_refused_within_budget("held geometry create", held_geometry_body(), &refusal);
}

/// A create body whose Property value the typed walk declines for an alias of
/// `@nest`, beside [`NUMBERS`] empty arrays under a term with a `@list`
/// container, each a list of its own.
fn nested_lists_body() -> Bytes {
    let mut body = String::with_capacity(NUMBERS * 3 + 256);
    body.push_str(r#"{"@context":[{"nesting":"@nest","a":{"@id":"https://example.org/a","@container":"@list"}}],"id":"urn:ngsi-ld:Big:1","type":"Big","v":{"type":"Property","value":{"nesting":{"b":1},"a":["#);
    body.push_str(&vec!["[]"; NUMBERS].join(","));
    body.push_str("]}}}");
    Bytes::from(body)
}

#[test]
fn a_create_whose_declined_value_holds_millions_of_lists_is_refused_before_the_processor_builds_them() {
    assert_refused_within_budget("nested lists create", nested_lists_body(), &values_refusal());
}

/// The entity value limit's refusal.
const fn values_refusal() -> PayloadBudgetExceeded {
    PayloadBudgetExceeded::EntityJsonValues { limit: entity_limit() }
}

/// A create body under a user `@context` that defines no core term, one
/// Relationship `r` carrying an inline entity whose Property `p` holds
/// [`NUMBERS`] numbers.
fn inline_entity_body() -> Bytes {
    numbers_body(
        r#"{"@context":[{"unrelated":"https://example.org/unrelated"}],"id":"urn:ngsi-ld:Big:1","type":"Big","r":{"type":"Relationship","object":"urn:ngsi-ld:T:1","entity":{"id":"urn:ngsi-ld:T:1","type":"T","p":{"type":"Property","value":["#,
        "]}}}}",
    )
}

/// Clauses 4.5.3.2 and 4.5.22.2: no write carries an inline Linked Entity,
/// and one is refused before the processor expands it, as the reading of the
/// expanded write refuses it.
#[test]
fn a_create_carrying_an_inline_entity_of_millions_of_numbers_is_refused_before_the_processor_reads_it() {
    let (expanded, peak) = expansion_peak(inline_entity_body());
    assert!(
        matches!(&expanded, Err(ExpansionError::Refused(_))),
        "the inline entity refuses the create, got {expanded:?}"
    );
    println!("refusing the inline entity create peaked at {peak} bytes");
    assert!(
        peak < PEAK_BUDGET,
        "refusing the inline entity create peaked at {peak} bytes, over the {PEAK_BUDGET} byte budget"
    );
}

/// Assert that the create `body` is refused with `refusal`, its route peaking
/// within [`PEAK_BUDGET`].
fn assert_refused_within_budget(name: &str, body: Bytes, refusal: &PayloadBudgetExceeded) {
    let (expanded, peak) = expansion_peak(body);
    assert!(
        matches!(&expanded, Err(ExpansionError::PayloadBudget(refused)) if refused == refusal),
        "{refusal} refuses the {name}, got {expanded:?}"
    );
    println!("refusing the {name} peaked at {peak} bytes");
    assert!(
        peak < PEAK_BUDGET,
        "refusing the {name} peaked at {peak} bytes, over the {PEAK_BUDGET} byte budget"
    );
}

/// The bounded expansion of the create `body`, taken the route a create
/// takes, and the most bytes the route held above what was allocated before
/// it.
fn expansion_peak(body: Bytes) -> (Result<(), ExpansionError>, u64) {
    let runtime = Builder::new_current_thread().enable_all().build().expect("the runtime builds");
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
    let mut request = Request::builder()
        .uri("/ngsi-ld/v1/entities")
        .header(CONTENT_TYPE, "application/ld+json")
        .header(CONTENT_LENGTH, body.len())
        .body(Body::from(body))
        .expect("the request builds");
    request.extensions_mut().insert(RequestDecodeBounds::new(position_limit(), entity_limit()));
    let extraction = DefaultBodyLimit::disable().layer(service_fn(|request: Request<Body>| async move {
        Ok::<_, Infallible>(JsonLd::<Entity>::from_request(request, &()).await)
    }));
    let mut expanded = None;

    let measured = allocation_counter::measure(|| {
        expanded = Some(runtime.block_on(async {
            let Ok(extracted) = extraction.oneshot(request).await;
            let JsonLd { body, context } = extracted.expect("the body is admitted");
            let context = admit_user_context(&engine, context).await.expect("the inline context is admitted");
            let entity = body.admitted(&context).await.expect("the body decodes");
            let expansion = EntityExpansion::prepare(&engine, &context)
                .await
                .expect("the context processes")
                .bounded_by(entity_limit())
                .holding_geometries_to(position_limit());
            expansion.entity(&entity, Normalization::Entity).await.map(|_document| ())
        }));
    });

    (expanded.expect("the route ran"), measured.bytes_max)
}
