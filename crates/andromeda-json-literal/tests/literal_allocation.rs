//! The allocations of admitting a JSON literal from its text, and of reading
//! one through a deserializer, which transcribes the value it delivers and
//! admits the transcript (clause 4.5.24 carries a `JsonProperty` value as such
//! a literal).
//!
//! The literal nests four levels deep and holds N and 2N numbers and strings,
//! some strings written with escapes, so the cost per value is pinned along
//! with the fixed cost. The counts are those of the second run; the first warms
//! every cache. The measurement counts the allocations of the calling thread
//! alone, so the other tests of the binary do not disturb it. A change that
//! moves a count updates its pinned figure in the same change.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_json_literal::{JsonLiteral, literal_fixture::nested_json};

/// The values of the smaller literal.
const VALUES: usize = 1_000;

/// Allocations admitting the literal of 1,000 and of 2,000 values from its
/// text.
const LITERAL_ADMISSION_ALLOCATIONS: [u64; 2] = [5_345, 10_796];

/// Allocations reading the literal of 1,000 and of 2,000 values through
/// `serde_json`'s reader, transcription and admission together.
const LITERAL_TRANSCRIPTION_ALLOCATIONS: [u64; 2] = [7_080, 14_252];

/// The allocations of a second run of `read` over the literal of `values`
/// values, the literal it gives checked against the text's own admission.
fn counted(values: usize, read: impl Fn(&str) -> JsonLiteral) -> u64 {
    let text = nested_json(values).expect("the literal is written");
    let admitted = JsonLiteral::admit(&text).expect("the literal is admitted");
    drop(read(&text));
    let mut literal = None;
    let measured = allocation_counter::measure(|| literal = Some(read(&text)));
    assert_eq!(literal.expect("the read ran"), admitted);
    measured.count_total
}

#[test]
fn admitting_a_nested_json_literal_makes_the_pinned_allocations() {
    let admit = |text: &str| JsonLiteral::admit(text).expect("the literal is admitted");
    assert_eq!([counted(VALUES, admit), counted(2 * VALUES, admit)], LITERAL_ADMISSION_ALLOCATIONS);
}

#[test]
fn transcribing_a_nested_json_literal_makes_the_pinned_allocations() {
    let transcribe = |text: &str| serde_json::from_str::<JsonLiteral>(text).expect("the literal is read");
    assert_eq!(
        [counted(VALUES, transcribe), counted(2 * VALUES, transcribe)],
        LITERAL_TRANSCRIPTION_ALLOCATIONS
    );
}
