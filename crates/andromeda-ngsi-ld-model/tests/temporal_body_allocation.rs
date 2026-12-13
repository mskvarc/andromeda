//! A Temporal Evolution a client writes is decoded from its text into the
//! typed model without a JSON tree of it (clause 5.6.11): what the decode
//! allocates is bounded by the instances the body writes, a fixed number each,
//! and not by a tree whose size grows with every node of the text.
//!
//! The counts are those of the second run; the first warms every cache. The
//! measurement counts the allocations of the calling thread alone, so the
//! other tests of the binary do not disturb it. A change that moves a count
//! updates its pinned figure in the same change.

use andromeda_ngsi_ld_model::{request_body::RequestBody, temporal::written_temporal_entity::WrittenTemporalEntity};
use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
use std::fmt::Write;

/// The attributes the created Temporal Evolution writes.
const ATTRIBUTES: usize = 3;

/// The instances each attribute of the smaller body holds.
const INSTANCES: usize = 1_000;

/// Allocations decoding the body of 1,000 and of 2,000 instances an
/// attribute: a fixed number for each instance, its own typed members, and
/// none for any JSON node of the text it was read from.
const TEMPORAL_BODY_ALLOCATIONS: [u64; 2] = [21_534, 43_137];

#[test]
fn a_temporal_body_is_decoded_without_a_tree() {
    // The text of a creation with `ATTRIBUTES` attributes of `instances`
    // instances each.
    let body = |instances: usize| {
        let mut text = String::from(r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle""#);
        for attribute in 0..ATTRIBUTES {
            write!(text, r#","attribute{attribute}":["#).expect("a string is written");
            for instance in 0..instances {
                if instance > 0 {
                    text.push(',');
                }
                write!(
                    text,
                    r#"{{"type":"Property","value":{instance},"observedAt":"2024-01-01T00:00:00Z","instanceId":"urn:ngsi-ld:instance:{attribute}:{instance}","unitCode":"CEL"}}"#
                )
                .expect("a string is written");
            }
            text.push(']');
        }
        text.push('}');
        text
    };
    let counted = |instances: usize| {
        let text = body(instances);
        let decode = || WrittenTemporalEntity::from_request_text(text.as_bytes(), ContextReading::keyword_spellings()).expect("the body decodes");
        drop(decode());
        let mut decoded = None;
        let measured = allocation_counter::measure(|| decoded = Some(decode()));
        let read = decoded.expect("the decode ran").attrs.values().map(Vec::len).sum::<usize>();
        assert_eq!(read, ATTRIBUTES * instances);
        measured.count_total
    };
    assert_eq!([INSTANCES, 2 * INSTANCES].map(counted), TEMPORAL_BODY_ALLOCATIONS);
}
