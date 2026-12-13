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
const TEMPORAL_BODY_ALLOCATIONS: [u64; 2] = [15_043, 30_046];

/// Allocations decoding the body of 1,000 and of 2,000 `[value, instant]`
/// pairs an attribute, written in the simplified temporal representation: a
/// fixed number for each pair (the elements of the pair, the vector they are
/// collected into, the value's literal), and none for any text of the
/// instance it stands for, a second literal of its value, a literal of its
/// instant or a vector of its members.
const SIMPLIFIED_BODY_ALLOCATIONS: [u64; 2] = [9_077, 18_083];

/// The allocations of decoding a second time the body `text`, which holds
/// `ATTRIBUTES` attributes of `instances` instances each.
///
/// # Errors
///
/// Returns the refusal of a body that does not decode.
fn decoding_count(text: &str, instances: usize) -> Result<u64, sonic_rs::Error> {
    let decode = || WrittenTemporalEntity::from_request_text(text.as_bytes(), ContextReading::keyword_spellings());
    drop(decode()?);
    let mut decoded = None;
    let measured = allocation_counter::measure(|| decoded = Some(decode()));
    let read = decoded.transpose()?.map_or(0, |entity| entity.attrs.values().map(Vec::len).sum::<usize>());
    assert_eq!(read, ATTRIBUTES * instances);
    Ok(measured.count_total)
}

#[test]
fn a_simplified_temporal_body_is_decoded_without_instance_text() {
    let body = |instances: usize| {
        let mut text = String::from(r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle""#);
        for attribute in 0..ATTRIBUTES {
            write!(text, r#","attribute{attribute}":{{"type":"Property","values":["#).expect("a string is written");
            for instance in 0..instances {
                if instance > 0 {
                    text.push(',');
                }
                write!(text, r#"[{instance},"2024-01-01T00:00:00Z"]"#).expect("a string is written");
            }
            text.push_str("]}");
        }
        text.push('}');
        text
    };
    let counted = |instances: usize| decoding_count(&body(instances), instances).expect("the body decodes");
    assert_eq!([INSTANCES, 2 * INSTANCES].map(counted), SIMPLIFIED_BODY_ALLOCATIONS);
}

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
    let counted = |instances: usize| decoding_count(&body(instances), instances).expect("the body decodes");
    assert_eq!([INSTANCES, 2 * INSTANCES].map(counted), TEMPORAL_BODY_ALLOCATIONS);
}
