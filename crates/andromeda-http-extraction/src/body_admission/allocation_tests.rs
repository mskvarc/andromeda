//! The allocations of admitting the text of a request body: the walk that
//! counts its values against the request limit, checks its numbers, strings and
//! member names, and captures its top-level `@context` and `id`, then the
//! clause 6.3.5 checks of the `@context` and the context specification read
//! from it. Each body is admitted at two sizes, N and 2N attributes, ordinates
//! or values, so the cost per member is pinned along with the fixed cost.
//!
//! The counts are those of the second admission of each body; the first warms
//! every cache. The measurement counts the allocations of the calling thread
//! alone, so the other tests of the binary do not disturb it. A change that
//! moves a count updates its pinned figure in the same change.

use crate::{
    body_admission::{ReadBody, TopLevel},
    content_kind::ContentKind,
    request_decode_bounds::RequestDecodeBounds,
    request_json_value_limit::RequestJsonValueLimit,
    request_links::PayloadCarrier,
};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::request_body_fixture::{BodyContext, OrdinateSpelling, entity_body, json_property_body, polygon_body};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use axum::{body::Bytes, http::Uri};
use std::num::NonZeroUsize;

/// The attributes of the smaller Entity body.
const ATTRIBUTES: usize = 50;

/// The positions of the smaller Polygon, 10,000 ordinates.
const POSITIONS: usize = 5_000;

/// The values of the smaller `JsonProperty`.
const JSON_VALUES: usize = 1_000;

/// Allocations admitting the `application/json` Entity body of 50 and of 100
/// attributes, read under the Core @context.
const CORE_ENTITY_BODY_ADMISSION_ALLOCATIONS: [u64; 2] = [10, 11];

/// Allocations admitting the `application/ld+json` Entity body of 50 and of
/// 100 attributes carrying the user @context that gives `a0` a container.
const USER_CONTEXT_ENTITY_BODY_ADMISSION_ALLOCATIONS: [u64; 2] = [13, 14];

/// Allocations admitting the Polygon body of 10,000 and of 20,000 fractional
/// ordinates.
const FRACTIONAL_POLYGON_BODY_ADMISSION_ALLOCATIONS: [u64; 2] = [8, 8];

/// Allocations admitting the Polygon body of 10,000 and of 20,000 integral
/// ordinates.
const INTEGRAL_POLYGON_BODY_ADMISSION_ALLOCATIONS: [u64; 2] = [8, 8];

/// Allocations admitting the `JsonProperty` body of 1,000 and of 2,000 values.
const JSON_PROPERTY_BODY_ADMISSION_ALLOCATIONS: [u64; 2] = [13, 14];

/// The body `text` as the request extraction hands it to admission, under the
/// default request limits: 4,000,000 request values, 1,000,000 geometry
/// positions and 1,000,000 entity values.
fn read_body(text: &str, context: BodyContext) -> ReadBody {
    let (content_kind, carrier) = match context {
        BodyContext::Core => (ContentKind::Json, PayloadCarrier::LinkHeader),
        BodyContext::User => (ContentKind::LdJson, PayloadCarrier::LdJsonBody),
    };
    let million = NonZeroUsize::new(1_000_000).expect("a positive limit");
    ReadBody {
        bytes: Bytes::from(text.to_owned()),
        content_kind,
        carrier,
        link_context: None,
        uri: Uri::from_static("/ngsi-ld/v1/entities"),
        value_limit: Some(RequestJsonValueLimit::new(JsonValueLimit::new(
            NonZeroUsize::new(4_000_000).expect("a positive limit"),
        ))),
        decode_bounds: Some(RequestDecodeBounds::new(GeometryPositionLimit::new(million), JsonValueLimit::new(million))),
        blocking_decode: None,
    }
}

/// The allocations of admitting the body `text`, written under `context`, a
/// second time.
fn counted_admission(text: &str, context: BodyContext) -> u64 {
    assert!(read_body(text, context).admit(TopLevel::Document).is_ok(), "the body is admitted");
    let body = read_body(text, context);
    let mut admitted = None;
    let measured = allocation_counter::measure(|| admitted = Some(body.admit(TopLevel::Document)));
    assert!(admitted.is_some_and(|admitted| admitted.is_ok()), "the body is admitted");
    measured.count_total
}

/// The allocations of admitting the Entity bodies of `ATTRIBUTES` and twice
/// as many attributes written under `context`.
fn entity_body_counts(context: BodyContext) -> [u64; 2] {
    [ATTRIBUTES, 2 * ATTRIBUTES].map(|attributes| counted_admission(&entity_body(attributes, context).expect("the body is written"), context))
}

/// The allocations of admitting the Polygon bodies of `POSITIONS` and twice
/// as many positions spelled as `spelling`.
fn polygon_body_counts(spelling: OrdinateSpelling) -> [u64; 2] {
    [POSITIONS, 2 * POSITIONS].map(|positions| counted_admission(&polygon_body(positions, spelling).expect("the body is written"), BodyContext::Core))
}

#[test]
fn admitting_an_entity_body_under_the_core_context_makes_the_pinned_allocations() {
    assert_eq!(entity_body_counts(BodyContext::Core), CORE_ENTITY_BODY_ADMISSION_ALLOCATIONS);
}

#[test]
fn admitting_an_entity_body_carrying_a_user_context_with_a_container_makes_the_pinned_allocations() {
    assert_eq!(entity_body_counts(BodyContext::User), USER_CONTEXT_ENTITY_BODY_ADMISSION_ALLOCATIONS);
}

#[test]
fn admitting_a_polygon_body_of_fractional_ordinates_makes_the_pinned_allocations() {
    assert_eq!(polygon_body_counts(OrdinateSpelling::Fractional), FRACTIONAL_POLYGON_BODY_ADMISSION_ALLOCATIONS);
}

#[test]
fn admitting_a_polygon_body_of_integral_ordinates_makes_the_pinned_allocations() {
    assert_eq!(polygon_body_counts(OrdinateSpelling::Integral), INTEGRAL_POLYGON_BODY_ADMISSION_ALLOCATIONS);
}

/// Allocations admitting the `application/json` Entity body of 50 and of 100
/// attributes, each carrying eight sub-attributes beside its `type` and
/// `value`: every attribute is an object of more than eight members, checked
/// for a repeated name through a hashed set its neighbours reuse once it is
/// cleared, and the Entity's own set grows once more for 100 attributes.
const SUB_ATTRIBUTE_ENTITY_BODY_ADMISSION_ALLOCATIONS: [u64; 2] = [12, 13];

/// An Entity body of `attributes` attributes, each carrying eight
/// sub-attributes beside its `type` and `value`.
fn sub_attribute_entity_body(attributes: usize) -> String {
    let sub_attributes = (0..8)
        .map(|sub| format!(r#""s{sub}":{{"type":"Property","value":{sub}}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let written = (0..attributes)
        .map(|attribute| format!(r#""a{attribute}":{{"type":"Property","value":{attribute},{sub_attributes}}}"#))
        .collect::<Vec<_>>()
        .join(",");
    format!(r#"{{"id":"urn:ngsi-ld:T:1","type":"T",{written}}}"#)
}

#[test]
fn admitting_an_entity_body_of_attributes_with_sub_attributes_makes_the_pinned_allocations() {
    let counts = [ATTRIBUTES, 2 * ATTRIBUTES].map(|attributes| counted_admission(&sub_attribute_entity_body(attributes), BodyContext::Core));
    assert_eq!(counts, SUB_ATTRIBUTE_ENTITY_BODY_ADMISSION_ALLOCATIONS);
}

#[test]
fn admitting_a_json_property_body_makes_the_pinned_allocations() {
    let counts = [JSON_VALUES, 2 * JSON_VALUES].map(|values| counted_admission(&json_property_body(values).expect("the body is written"), BodyContext::Core));
    assert_eq!(counts, JSON_PROPERTY_BODY_ADMISSION_ALLOCATIONS);
}
