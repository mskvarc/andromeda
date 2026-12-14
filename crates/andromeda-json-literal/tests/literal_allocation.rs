//! The allocations of admitting a JSON literal from its text, and of reading
//! one through the JSON reader, which lends the text as written (clause 4.5.24
//! carries a `JsonProperty` value as such a literal).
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
use andromeda_json_literal::{
    JsonLiteral,
    literal_fixture::{Flattened, nested_json},
    piece::JsonPiece,
};

/// The values of the smaller literal.
const VALUES: usize = 1_000;

/// Allocations admitting the literal of 1,000 and of 2,000 values from its
/// text, among them the text it is written into: its strings written with
/// escapes are spelled again, so its canonical text differs from the text
/// read.
const LITERAL_ADMISSION_ALLOCATIONS: [u64; 2] = [10, 11];

/// Allocations reading the literal of 1,000 and of 2,000 values through
/// the JSON reader and admission together.
const LITERAL_TRANSCRIPTION_ALLOCATIONS: [u64; 2] = [11, 12];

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
    let transcribe = |text: &str| sonic_rs::from_str::<JsonLiteral>(text).expect("the literal is read");
    assert_eq!(
        [counted(VALUES, transcribe), counted(2 * VALUES, transcribe)],
        LITERAL_TRANSCRIPTION_ALLOCATIONS
    );
}

/// Allocations admitting the JSON-LD processor's value of the literal of
/// 1,000 and of 2,000 values.
const PROCESSOR_VALUE_ADMISSION_ALLOCATIONS: [u64; 2] = [17, 19];

#[test]
fn admitting_the_processor_value_of_a_nested_json_literal_makes_the_pinned_allocations() {
    let counted = |values: usize| {
        let admitted = JsonLiteral::admit(&nested_json(values).expect("the literal is written")).expect("the literal is admitted");
        let value = admitted.to_processor_json().expect("the processor reads the literal");
        let admit = || JsonLiteral::from_processor_json(&value).expect("the value is admitted");
        drop(admit());
        let mut literal = None;
        let measured = allocation_counter::measure(|| literal = Some(admit()));
        assert_eq!(literal.expect("the admission ran"), admitted);
        measured.count_total
    };
    assert_eq!([counted(VALUES), counted(2 * VALUES)], PROCESSOR_VALUE_ADMISSION_ALLOCATIONS);
}

/// Allocations reading the literal of 1,000 and of 2,000 values through
/// serde's buffer for a flattened struct, which delivers it value by value,
/// buffer, transcription and admission together.
const LITERAL_DELIVERED_ALLOCATIONS: [u64; 2] = [708, 1_391];

#[test]
fn reading_a_nested_json_literal_value_by_value_makes_the_pinned_allocations() {
    let counted = |values: usize| {
        let text = nested_json(values).expect("the literal is written");
        let document = format!(r#"{{"json":{text}}}"#);
        let deliver = || sonic_rs::from_str::<Flattened<JsonLiteral>>(&document).expect("the literal is read").inner.json;
        drop(deliver());
        let mut literal = None;
        let measured = allocation_counter::measure(|| literal = Some(deliver()));
        assert_eq!(literal.expect("the read ran"), JsonLiteral::admit(&text).expect("the literal is admitted"));
        measured.count_total
    };
    assert_eq!([counted(VALUES), counted(2 * VALUES)], LITERAL_DELIVERED_ALLOCATIONS);
}

/// Allocations admitting a literal of 1,000 and of 2,000 numbers nesting four
/// levels deep, every number in its canonical spelling: the literal's fixed
/// cost alone, the same for either count.
const CANONICAL_NUMBER_ALLOCATIONS: [u64; 2] = [3, 3];

/// Allocations admitting the same literals with every number in another
/// spelling than its canonical one: the literal's fixed cost and the text it
/// is written into once it differs from the text read, the same for either
/// count, each number written again from its value on the stack.
const REWRITTEN_NUMBER_ALLOCATIONS: [u64; 2] = [4, 4];

/// The text of a literal nesting four levels deep (an object of an array of an
/// object of an array) that holds `count` numbers, each spelled by `spell`
/// from its index.
fn numbers(count: usize, spell: impl Fn(usize) -> String) -> String {
    let spelled = (0..count).map(spell).collect::<Vec<_>>().join(",");
    format!(r#"{{"readings":[{{"values":[{spelled}]}}]}}"#)
}

/// The allocations of a second admission of the literal `text`.
fn admission_allocations(text: &str) -> u64 {
    drop(JsonLiteral::admit(text).expect("the literal is admitted"));
    allocation_counter::measure(|| drop(JsonLiteral::admit(text).expect("the literal is admitted"))).count_total
}

#[test]
fn a_number_already_in_its_canonical_spelling_costs_no_allocation() {
    let canonical = |index: usize| {
        if index.is_multiple_of(2) {
            (index * 10 + 1).to_string()
        } else {
            format!("-{index}.75")
        }
    };
    let rewritten = |index: usize| format!("{index}.50");
    assert_eq!(
        [VALUES, 2 * VALUES].map(|count| admission_allocations(&numbers(count, canonical))),
        CANONICAL_NUMBER_ALLOCATIONS
    );
    assert_eq!(
        [VALUES, 2 * VALUES].map(|count| admission_allocations(&numbers(count, rewritten))),
        REWRITTEN_NUMBER_ALLOCATIONS
    );
}

/// Allocations admitting a literal of 1,000 and of 2,000 member names, four
/// to an object, each naming a number in its canonical spelling: the
/// literal's fixed cost alone, the same for either count.
const MEMBER_NAME_ALLOCATIONS: [u64; 2] = [3, 3];

/// The text of an array of objects holding `count` member names, four to an
/// object, every value a number in its canonical spelling.
fn named_members(count: usize) -> String {
    let objects = (0..count / 4)
        .map(|index| format!(r#"{{"speed":{},"heading":1.5,"level":-2,"count":0}}"#, index * 10 + 1))
        .collect::<Vec<_>>()
        .join(",");
    format!("[{objects}]")
}

#[test]
fn a_member_name_costs_no_allocation() {
    assert_eq!(
        [VALUES, 2 * VALUES].map(|count| admission_allocations(&named_members(count))),
        MEMBER_NAME_ALLOCATIONS
    );
}

/// Allocations admitting a literal of 1,200 and of 2,400 member names,
/// twelve to an object, each naming a number in its canonical spelling: an
/// object of more than eight members is checked for a repeated name through
/// a hashed set its neighbours reuse once it is cleared, so the count is the
/// same for either size.
const MANY_MEMBER_NAME_ALLOCATIONS: [u64; 2] = [5, 5];

/// The text of an array of objects holding `count` member names, twelve to
/// an object, every value a number in its canonical spelling.
fn many_named_members(count: usize) -> String {
    let objects = (0..count / 12)
        .map(|index| {
            let members = (0..12).map(|member| format!(r#""m{member}":{}"#, index * 10 + 1)).collect::<Vec<_>>().join(",");
            format!("{{{members}}}")
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("[{objects}]")
}

#[test]
fn an_object_of_many_members_costs_no_allocation_of_its_own() {
    assert_eq!(
        [1_200, 2_400].map(|count| admission_allocations(&many_named_members(count))),
        MANY_MEMBER_NAME_ALLOCATIONS
    );
}

/// Allocations admitting a literal of 1,000 and of 2,000 strings, four to an
/// object, each written with an escape IETF RFC 8785 section 3.2.2.2 does not
/// use and so spelled again: the literal's fixed cost, the text it is written
/// into once it differs from the text read and the JSON reader's room for
/// unescaping a string, the same for either count.
const ESCAPED_STRING_ALLOCATIONS: [u64; 2] = [6, 6];

/// The text of an array of objects holding `count` member names, four to an
/// object, each naming the string `xé` with `é` written as its escape.
fn escaped_strings(count: usize) -> String {
    let value = format!("\"x\\u{:04x}\"", 0xE9);
    let objects = (0..count / 4)
        .map(|_| format!(r#"{{"speed":{value},"heading":{value},"level":{value},"count":{value}}}"#))
        .collect::<Vec<_>>()
        .join(",");
    format!("[{objects}]")
}

#[test]
fn a_string_written_with_an_escape_costs_no_allocation_of_its_own() {
    let admitted = JsonLiteral::admit(&escaped_strings(4)).expect("the literal is admitted");
    assert_eq!(admitted.text(), r#"[{"speed":"xé","heading":"xé","level":"xé","count":"xé"}]"#);
    assert_eq!(
        [VALUES, 2 * VALUES].map(|count| admission_allocations(&escaped_strings(count))),
        ESCAPED_STRING_ALLOCATIONS
    );
}

/// Allocations finding the last member of an object of 1,000 and of 2,000
/// members, every fourth name written with an escape: the JSON reader's room
/// for unescaping a name, the same for either count.
const MEMBER_LOOKUP_ALLOCATIONS: [u64; 2] = [2, 2];

/// An object of `count` members, every fourth name written with an escape,
/// the last named `last`.
fn escaped_names(count: usize) -> String {
    let members = (0..count)
        .map(|index| match index {
            last if last + 1 == count => format!(r#""last":{index}"#),
            escaped if escaped.is_multiple_of(4) => format!(r#""n\t{escaped}":{escaped}"#),
            plain => format!(r#""n{plain}":{plain}"#),
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("{{{members}}}")
}

#[test]
fn finding_a_member_by_name_makes_the_pinned_allocations() {
    let counted = |count: usize| {
        let text = escaped_names(count);
        let piece = JsonPiece::new(&text);
        let mut found = piece.member("last");
        let measured = allocation_counter::measure(|| found = piece.member("last"));
        assert_eq!(found.map(JsonPiece::text), Some((count - 1).to_string().as_str()));
        measured.count_total
    };
    assert_eq!([counted(VALUES), counted(2 * VALUES)], MEMBER_LOOKUP_ALLOCATIONS);
}

/// Allocations counting how many containers deep the literal of 1,000 and of
/// 2,000 values nests: the token reader's room for unescaping a string,
/// grown to the longest one written with an escape, the same for either
/// count.
const LITERAL_LEVELS_ALLOCATIONS: [u64; 2] = [3, 3];

#[test]
fn counting_the_levels_of_a_nested_json_literal_makes_the_pinned_allocations() {
    let counted = |values: usize| {
        let literal = JsonLiteral::admit(&nested_json(values).expect("the literal is written")).expect("the literal is admitted");
        let mut levels = literal.piece().levels();
        let measured = allocation_counter::measure(|| levels = literal.piece().levels());
        assert_eq!(levels, 4);
        measured.count_total
    };
    assert_eq!([counted(VALUES), counted(2 * VALUES)], LITERAL_LEVELS_ALLOCATIONS);
}

/// Allocations of the literal of one value read in place, for a whole
/// number, a number with a fraction, a number in another spelling than its
/// canonical one and a string: the text the literal holds alone, a number
/// written again from its value spelled on the stack first.
const SCALAR_LITERAL_ALLOCATIONS: [u64; 4] = [1, 1, 1, 1];

#[test]
fn a_scalar_literal_makes_the_pinned_allocations() {
    let counted = |text: &str| {
        drop(JsonPiece::new(text).to_literal().expect("a literal"));
        allocation_counter::measure(|| drop(JsonPiece::new(text).to_literal().expect("a literal"))).count_total
    };
    assert_eq!(["1", "1.5", "1.50", r#""x""#].map(counted), SCALAR_LITERAL_ALLOCATIONS);
}
