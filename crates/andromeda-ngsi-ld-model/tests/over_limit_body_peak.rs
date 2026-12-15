//! The memory a request body over the entity value limit costs to read, for
//! the three bodies whose children grow without bound: an entity of concise
//! attributes, an attribute of instances, and an instance of sub-attributes.
//!
//! Each body is read at two sizes past the limit and refused where its
//! reading stops, and the peak of the bytes the reading holds at once may not
//! grow with the second size: what is read past the limit is skipped, not
//! collected first (ETSI GS CIM 009 v1.9.1 clause 6.3.2). The body text is written before the measurement, so the
//! peak is the reading's own. A body within the limit is read whole, and its
//! peak is pinned.
//!
//! The measurement counts the allocations of the calling thread alone, so the
//! other tests of the binary do not disturb it. A change that moves a pinned
//! figure updates it in the same change.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::{
    attribute::instance::AttributeValue,
    bounded_read_failure::BoundedReadFailure,
    entity::Entity,
    request_body::{DecodeBounds, read_within_bounds},
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::{context_terms::ContextTerms, payload_budget::PayloadBudgetExceeded};
use std::{fmt::Write, num::NonZeroUsize};

/// The entity value limit the bodies are read against.
const ENTITY_VALUES: usize = 1_000;

/// The children of the smaller body past the limit.
const CHILDREN: usize = 20_000;

/// The bytes the peak of reading the larger body may exceed the peak of
/// reading the smaller one by: what holds the child being read, never the
/// children past the limit.
const PEAK_GROWTH: u64 = 1_024;

/// The peak bytes of reading, within the limit, a body of 200 concise
/// attributes, one of 100 instances and one of 200 sub-attributes.
const WITHIN_LIMIT_PEAKS: [u64; 3] = [201_375, 194_823, 218_743];

/// The decode bounds of the default geometry position limit and an entity
/// value limit of `ENTITY_VALUES`.
const fn bounds() -> DecodeBounds {
    DecodeBounds::new(
        GeometryPositionLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")),
        JsonValueLimit::new(NonZeroUsize::new(ENTITY_VALUES).expect("a positive limit")),
    )
}

/// An Entity body whose members after `id` and `type` are `members`.
fn entity(members: &str) -> String {
    format!(r#"{{"id":"urn:ngsi-ld:T:1","type":"T",{members}}}"#)
}

/// `count` members `{prefix}0` to `{prefix}{count - 1}`, each holding its
/// index as a number.
fn numbered(prefix: &str, count: usize) -> String {
    let mut members = String::new();
    for index in 0..count {
        let separator = if index == 0 { "" } else { "," };
        write!(members, r#"{separator}"{prefix}{index}":{index}"#).expect("a String takes every write");
    }
    members
}

/// An Entity body of `count` concise attributes.
fn concise_attributes(count: usize) -> String {
    entity(&numbered("a", count))
}

/// An Entity body of one attribute holding `count` instances.
fn instances(count: usize) -> String {
    let mut array = String::new();
    for index in 0..count {
        let separator = if index == 0 { "" } else { "," };
        write!(array, r#"{separator}{{"type":"Property","value":{index}}}"#).expect("a String takes every write");
    }
    entity(&format!(r#""a":[{array}]"#))
}

/// An Entity body of one instance holding `count` sub-attributes.
fn sub_attributes(count: usize) -> String {
    entity(&format!(r#""a":{{"type":"Property","value":0,{}}}"#, numbered("s", count)))
}

/// What `text` reads into, and the peak bytes the second reading holds.
fn peak_of(text: &str) -> (Result<Entity<AttributeValue>, BoundedReadFailure>, u64) {
    let terms = ContextTerms::keyword_spellings();
    let read = || read_within_bounds::<Entity<AttributeValue>>(text.as_bytes(), terms.reading(), bounds());
    drop(read());
    let mut outcome = None;
    let measured = allocation_counter::measure(|| outcome = Some(read()));
    (outcome.expect("the read ran"), measured.bytes_max)
}

/// The Entity a body within the limit reads into, and the peak bytes of
/// reading it.
fn read_whole(text: &str) -> (Entity<AttributeValue>, u64) {
    let (outcome, peak) = peak_of(text);
    (outcome.expect("the body reads"), peak)
}

/// The peak bytes of reading the bodies `body` writes for `CHILDREN` and
/// four times as many children, each refused over the entity value limit.
fn peaks(body: fn(usize) -> String) -> [u64; 2] {
    [CHILDREN, 4 * CHILDREN].map(|children| {
        let (outcome, peak) = peak_of(&body(children));
        assert!(
            matches!(&outcome, Err(BoundedReadFailure::OverBudget(PayloadBudgetExceeded::EntityJsonValues { .. }))),
            "{children} children: {outcome:?}"
        );
        peak
    })
}

/// Assert that the peak of the larger body stays within `PEAK_GROWTH` of the
/// smaller one's.
fn assert_bounded([smaller, larger]: [u64; 2]) {
    assert!(larger <= smaller + PEAK_GROWTH, "the peak grew from {smaller} to {larger} bytes");
}

/// The one attribute `a` of `entity`.
fn attribute_a(entity: &Entity<AttributeValue>) -> &AttributeValue {
    entity.attrs.get("a").expect("the attribute a")
}

#[test]
fn reading_concise_attributes_past_the_limit_holds_no_more_for_more_of_them() {
    assert_bounded(peaks(concise_attributes));
}

#[test]
fn reading_instances_past_the_limit_holds_no_more_for_more_of_them() {
    assert_bounded(peaks(instances));
}

#[test]
fn reading_sub_attributes_past_the_limit_holds_no_more_for_more_of_them() {
    assert_bounded(peaks(sub_attributes));
}

#[test]
fn reading_bodies_within_the_limit_holds_the_pinned_peaks() {
    let (attributes, attributes_peak) = read_whole(&concise_attributes(200));
    pretty_assertions::assert_eq!(attributes.attrs.len(), 200);
    let (instanced, instances_peak) = read_whole(&instances(100));
    assert!(matches!(attribute_a(&instanced), AttributeValue::Multiple(read) if read.len() == 100));
    let (nested, sub_attributes_peak) = read_whole(&sub_attributes(200));
    assert!(matches!(attribute_a(&nested), AttributeValue::Single(instance) if instance.common().sub_attributes.len() == 200));
    pretty_assertions::assert_eq!([attributes_peak, instances_peak, sub_attributes_peak], WITHIN_LIMIT_PEAKS);
}
