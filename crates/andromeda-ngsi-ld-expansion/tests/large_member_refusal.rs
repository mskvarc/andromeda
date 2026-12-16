//! A `Relationship` `object`, a `ListRelationship` `objectList`, a
//! `VocabProperty` `vocab`, a `LanguageProperty` `languageMap` and an entity `scope` of millions
//! of entries cost the broker a bounded amount of memory (clause 6.3.2).
//!
//! Each body stays under the default request value limit of 4,000,000 and is
//! far over the entity value limit of 1,000,000. The body is decoded within the
//! entity value limit, which stops recording a member at the first value past
//! it and refuses the body there, so the refusal peaks well under what the
//! whole member would cost and nothing of the entity reaches the walk.
//!
//! The measurement counts the allocations of the calling thread alone, so the
//! other tests of the binary do not disturb it.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_json_literal::raw_json::RawJson;
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::{
    attribute::instance::AttributeValue,
    bounded_read_failure::BoundedReadFailure,
    entity::Entity,
    request_body::{DecodeBounds, read_within_bounds},
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::{compact_node::context_reading::ContextReading, payload_budget::PayloadBudgetExceeded};
use std::{
    fmt::{Error as FormatError, Write},
    num::NonZeroUsize,
};

/// The default entity value limit.
const ENTITY_VALUES: usize = 1_000_000;

/// Decoding a body past the entity value limit may peak this far.
const DECODE_PEAK_BUDGET: u64 = 400 * 1024 * 1024;

/// A create body: `head`, `count` entries each written by `entry`, and `tail`.
fn body(head: &str, count: usize, tail: &str, entry: impl Fn(&mut String, usize) -> Result<(), FormatError>) -> Result<RawJson, FormatError> {
    let mut body = String::with_capacity(count * 24 + head.len() + tail.len());
    body.push_str(head);
    for number in 0..count {
        if number > 0 {
            body.push(',');
        }
        entry(&mut body, number)?;
    }
    body.push_str(tail);
    Ok(RawJson::validated(body).expect("the body is JSON"))
}

/// The default entity value limit.
const fn entity_limit() -> JsonValueLimit {
    JsonValueLimit::new(NonZeroUsize::new(ENTITY_VALUES).expect("a positive limit"))
}

/// Assert that decoding `body` within the entity limit refuses it with the
/// entity value limit, the refusal peaking within `DECODE_PEAK_BUDGET`.
fn assert_refused_within_budget(body: &RawJson) {
    let mut decoded = None;
    let decoding = allocation_counter::measure(|| {
        decoded = Some(read_within_bounds::<Entity<AttributeValue>>(
            body.text().as_bytes(),
            ContextReading::keyword_spellings(),
            DecodeBounds::new(GeometryPositionLimit::new(NonZeroUsize::MIN.saturating_add(999_999)), entity_limit()),
        ));
    });
    println!("a body of {} bytes: decoding peaked at {} bytes", body.text().len(), decoding.bytes_max);
    match decoded.expect("the decoding ran") {
        Err(BoundedReadFailure::OverBudget(PayloadBudgetExceeded::EntityJsonValues { limit })) => assert_eq!(limit, entity_limit()),
        other => panic!("the entity limit refuses the body, got {:?}", other.map(|_| ())),
    }
    assert!(
        decoding.bytes_max < DECODE_PEAK_BUDGET,
        "decoding the body peaked at {} bytes, over the {DECODE_PEAK_BUDGET} byte budget",
        decoding.bytes_max
    );
}

#[test]
fn a_relationship_of_millions_of_targets_is_refused_before_it_is_expanded() {
    let body = body(
        r#"{"id":"urn:ngsi-ld:Big:1","type":"Big","r":{"type":"Relationship","object":["#,
        2_000_000,
        "]}}",
        |text, number| write!(text, r#""urn:ngsi-ld:Target:{number}""#),
    )
    .expect("the body is written");
    assert_refused_within_budget(&body);
}

#[test]
fn a_list_relationship_of_millions_of_objects_is_refused_before_it_is_expanded() {
    let body = body(
        r#"{"id":"urn:ngsi-ld:Big:1","type":"Big","r":{"type":"ListRelationship","objectList":["#,
        1_500_000,
        "]}}",
        |text, number| write!(text, r#""urn:ngsi-ld:Target:{number}""#),
    )
    .expect("the body is written");
    assert_refused_within_budget(&body);
}

#[test]
fn a_vocab_property_of_millions_of_terms_is_refused_before_it_is_expanded() {
    let body = body(
        r#"{"id":"urn:ngsi-ld:Big:1","type":"Big","v":{"type":"VocabProperty","vocab":["#,
        2_000_000,
        "]}}",
        |text, number| write!(text, r#""term{number}""#),
    )
    .expect("the body is written");
    assert_refused_within_budget(&body);
}

#[test]
fn a_language_map_of_millions_of_strings_under_one_tag_is_refused_before_it_is_expanded() {
    let body = body(
        r#"{"id":"urn:ngsi-ld:Big:1","type":"Big","l":{"type":"LanguageProperty","languageMap":{"en":["#,
        3_900_000,
        "]}}}",
        |text, _number| write!(text, r#""s""#),
    )
    .expect("the body is written");
    assert_refused_within_budget(&body);
}

#[test]
fn a_language_map_of_millions_of_tags_is_refused_before_it_is_expanded() {
    let body = body(
        r#"{"id":"urn:ngsi-ld:Big:1","type":"Big","l":{"type":"LanguageProperty","languageMap":{"#,
        3_900_000,
        "}}}",
        |text, number| write!(text, r#""x-{number}":"s""#),
    )
    .expect("the body is written");
    assert_refused_within_budget(&body);
}

#[test]
fn an_entity_scope_of_millions_of_scopes_is_refused_before_it_is_expanded() {
    let body = body(r#"{"id":"urn:ngsi-ld:Big:1","type":"Big","scope":["#, 3_900_000, "]}", |text, number| {
        write!(text, r#""/s{number}""#)
    })
    .expect("the body is written");
    assert_refused_within_budget(&body);
}
