use crate::{
    compacted::{Compacted, CompactedObject, ProcessorCompacted},
    compacted_key::CompactedKey,
};
use andromeda_json_literal::processor_json::ProcessorJsonReader;
use std::sync::Arc;

/// The names of `object`'s members, in the order it hands them over.
fn names(object: &CompactedObject<'_>) -> Vec<String> {
    object.iter().map(|(name, _)| name.to_string()).collect()
}

/// A `true` member for each of `names`, in that order.
fn members_of(names: &[&str]) -> Vec<(CompactedKey, Compacted<'static>)> {
    names.iter().map(|name| (CompactedKey::unchecked(name), Compacted::Boolean(true))).collect()
}

/// `count` numeric names in the order the store's binary JSON hands an
/// object's keys back in: the shorter name first, names of one length by their
/// bytes.
fn shortest_first_names(count: usize) -> Vec<String> {
    let mut names: Vec<String> = (0..count).map(|number| number.to_string()).collect();
    names.sort_by(|left, right| left.len().cmp(&right.len()).then_with(|| left.cmp(right)));
    names
}

#[test]
fn distinct_members_are_held_in_the_order_of_their_names_compared_as_bytes() {
    let object = CompactedObject::of_distinct(members_of(&["\u{e9}", "a", "Z", "aa", "B"]));

    pretty_assertions::assert_eq!(names(&object), ["B", "Z", "a", "aa", "\u{e9}"]);
}

#[test]
fn a_name_written_twice_keeps_its_first_key_and_its_last_value() {
    let first = CompactedKey::unchecked("a");
    let object = CompactedObject::of_written(vec![
        (first.clone(), Compacted::Boolean(true)),
        (CompactedKey::unchecked("b"), Compacted::Null),
        (CompactedKey::unchecked("a"), Compacted::Boolean(false)),
        (CompactedKey::unchecked("a"), Compacted::Null),
    ]);

    pretty_assertions::assert_eq!(names(&object), ["a", "b"]);
    assert!(object.get("a").is_some_and(Compacted::is_null));
    assert!(object.iter().next().is_some_and(|(name, _)| Arc::ptr_eq(name.text(), first.text())));
}

#[test]
fn a_member_is_found_by_its_name() {
    let object = CompactedObject::of_written(vec![
        (CompactedKey::unchecked("z"), Compacted::Null),
        (CompactedKey::unchecked("m"), Compacted::Boolean(true)),
    ]);

    assert!(object.get("z").is_some_and(Compacted::is_null));
    assert!(object.get("m").is_some_and(|value| !value.is_null()));
    assert!(object.get("a").is_none());
}

#[test]
fn an_empty_object_has_no_member() {
    let object = CompactedObject::of_written(Vec::new());

    pretty_assertions::assert_eq!(object.len(), 0);
    assert!(object.get("a").is_none() && object.iter().next().is_none());
}

#[test]
fn a_processor_object_of_a_hundred_thousand_members_in_shortest_first_order_reads_in_byte_order() {
    let arrival = shortest_first_names(100_000);
    let mut expected = arrival.clone();
    expected.sort();

    let members = arrival.iter().map(|name| (name.clone(), Compacted::Boolean(true))).collect();
    let Compacted::Object(object) = ProcessorCompacted.object(members) else {
        panic!("a processor object reads as an object");
    };

    pretty_assertions::assert_eq!(arrival[..4], ["0", "1", "2", "3"]);
    pretty_assertions::assert_eq!(expected[..4], ["0", "1", "10", "100"]);
    pretty_assertions::assert_eq!(names(&object), expected);
}
