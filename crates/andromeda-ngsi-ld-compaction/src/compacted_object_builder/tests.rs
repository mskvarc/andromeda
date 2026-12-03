use crate::{
    array_form::ArrayForm,
    compacted::{Compacted, CompactedObject},
    compacted_key::CompactedKey,
    compacted_object_builder::{CompactedObjectBuilder, INDEXED_FROM, MemberIndex},
    member_insertion::add_value,
    undecidable::Undecidable,
};
use std::sync::Arc;

/// The names of `object`'s members, in the order it hands them over.
fn names(object: &CompactedObject<'_>) -> Vec<String> {
    object.iter().map(|(name, _)| name.to_string()).collect()
}

/// A builder holding a `true` member for each of `names`, added in that
/// order.
fn builder_of<S: AsRef<str>>(names: &[S]) -> CompactedObjectBuilder<'static> {
    let mut object = CompactedObjectBuilder::with_capacity(names.len());
    for name in names {
        object.insert(Arc::from(name.as_ref()), Compacted::Boolean(true));
    }
    object
}

#[test]
fn members_are_finished_in_the_order_of_their_names_whatever_order_they_arrive_in() {
    for arrival in [["m", "z", "a", "q"], ["a", "m", "q", "z"], ["z", "q", "m", "a"]] {
        pretty_assertions::assert_eq!(names(&builder_of(&arrival).finish()), ["a", "m", "q", "z"], "{arrival:?}");
    }
}

#[test]
fn names_are_finished_in_the_order_of_their_bytes() {
    pretty_assertions::assert_eq!(names(&builder_of(&["\u{e9}", "a", "Z", "aa", "B"]).finish()), ["B", "Z", "a", "aa", "\u{e9}"]);
}

#[test]
fn a_member_lands_first_in_the_middle_and_last() {
    let mut object = builder_of(&["b", "d"]);
    object.insert(Arc::from("c"), Compacted::Null);
    object.insert(Arc::from("a"), Compacted::Null);
    object.insert(Arc::from("e"), Compacted::Null);
    let object = object.finish();

    pretty_assertions::assert_eq!(names(&object), ["a", "b", "c", "d", "e"]);
    assert!(object.get("c").is_some_and(Compacted::is_null) && object.get("b").is_some_and(|value| !value.is_null()));
}

#[test]
fn a_name_set_twice_holds_one_member_with_its_first_key_and_the_later_value() {
    let first = CompactedKey::unchecked("a");
    let mut object = CompactedObjectBuilder::new();
    object.insert(first.clone(), Compacted::Boolean(true));
    object.insert(Arc::from("b"), Compacted::Boolean(true));
    object.insert(Arc::from("a"), Compacted::Null);
    if let Some(value) = object.get_mut("b") {
        *value = Compacted::Null;
    }
    let object = object.finish();

    pretty_assertions::assert_eq!(object.len(), 2);
    assert!(object.get("a").is_some_and(Compacted::is_null) && object.get("b").is_some_and(Compacted::is_null));
    assert!(object.iter().next().is_some_and(|(name, _)| Arc::ptr_eq(name.text(), first.text())));
}

#[test]
fn an_empty_object_has_no_member() {
    let mut object = CompactedObjectBuilder::new();

    assert!(object.get_mut("a").is_none() && object.only_member().is_none());
    pretty_assertions::assert_eq!(object.finish().len(), 0);
}

#[test]
fn a_held_name_is_found_on_either_side_of_the_index_threshold() {
    for count in [INDEXED_FROM - 1, INDEXED_FROM, INDEXED_FROM + 1, 4 * INDEXED_FROM] {
        let arrival: Vec<String> = (0..count).rev().map(|number| format!("m{number:03}")).collect();
        for mut object in [builder_of(&arrival), {
            let mut grown = CompactedObjectBuilder::new();
            for name in &arrival {
                grown.insert(Arc::from(name.as_str()), Compacted::Boolean(true));
            }
            grown
        }] {
            for name in &arrival {
                add_value(&mut object, &CompactedKey::unchecked(name), Compacted::Null, ArrayForm::Collapsed);
            }
            assert!(object.get_mut("absent").is_none(), "{count}");
            let object = object.finish();
            pretty_assertions::assert_eq!(object.len(), count);
            for name in &arrival {
                assert!(
                    matches!(object.get(name), Some(Compacted::Array(items)) if items.len() == 2),
                    "{name} of {count}"
                );
            }
        }
    }
}

// Members held in arrival order until `finish()`, with one index entry per
// name, show that no add reorders or shifts the members: the one sort at
// `finish()` is the only reordering, so the build stays n log n.
#[test]
fn members_wait_in_arrival_order_and_are_indexed_once_per_name_from_the_threshold_on() {
    let arrival: Vec<String> = (0..100_000).rev().map(|number| format!("m{number:06}")).collect();
    let mut object = CompactedObjectBuilder::new();
    for (held, name) in (1..).zip(&arrival) {
        let name = CompactedKey::unchecked(name);
        add_value(&mut object, &name, Compacted::Boolean(true), ArrayForm::Collapsed);
        add_value(&mut object, &name, Compacted::Boolean(false), ArrayForm::Collapsed);
        match &object.index {
            None => assert!(held < INDEXED_FROM, "no index at {held} members"),
            Some(index) => assert!(held >= INDEXED_FROM && index.len() == held, "{} index entries at {held} members", index.len()),
        }
    }

    pretty_assertions::assert_eq!(object.members.len(), arrival.len());
    assert!(object.members.iter().zip(&arrival).all(|((name, _), arrived)| **name == **arrived));
    let index = object.index.as_ref().expect("an object of a hundred thousand members is indexed");
    assert!(arrival.iter().enumerate().all(|(position, name)| index.get(name.as_str()) == Some(&position)));
}

#[test]
fn a_builder_created_with_room_for_the_threshold_is_indexed_from_the_start() {
    assert!(CompactedObjectBuilder::with_capacity(INDEXED_FROM - 1).index.is_none());
    assert!(
        CompactedObjectBuilder::with_capacity(INDEXED_FROM)
            .index
            .as_ref()
            .is_some_and(MemberIndex::is_empty)
    );
}

#[test]
fn an_object_of_a_hundred_thousand_members_in_reverse_name_order_finishes_in_name_order() {
    let arrival: Vec<String> = (0..100_000).rev().map(|number| format!("m{number:06}")).collect();
    let mut object = CompactedObjectBuilder::new();
    for name in &arrival {
        add_value(&mut object, &CompactedKey::unchecked(name), Compacted::Boolean(true), ArrayForm::Collapsed);
    }
    let finished = names(&object.finish());

    pretty_assertions::assert_eq!(finished[..3], ["m000000", "m000001", "m000002"]);
    assert!(finished.iter().enumerate().all(|(number, name)| *name == format!("m{number:06}")));
    pretty_assertions::assert_eq!(finished.len(), 100_000);
}

#[test]
fn an_object_of_a_hundred_thousand_members_in_shortest_first_order_finishes_in_byte_order() {
    // The order the store's binary JSON hands an object's keys back in.
    let mut arrival: Vec<String> = (0..100_000).map(|number: u32| number.to_string()).collect();
    arrival.sort_by(|left, right| left.len().cmp(&right.len()).then_with(|| left.cmp(right)));
    let mut expected = arrival.clone();
    expected.sort();
    let mut object = CompactedObjectBuilder::with_capacity(arrival.len());
    for name in &arrival {
        add_value(&mut object, &CompactedKey::unchecked(name), Compacted::Boolean(true), ArrayForm::Collapsed);
    }
    let finished = names(&object.finish());

    pretty_assertions::assert_eq!(arrival[..4], ["0", "1", "2", "3"]);
    pretty_assertions::assert_eq!(finished[..6], ["0", "1", "10", "100", "1000", "10000"]);
    pretty_assertions::assert_eq!(finished, expected);
}

#[test]
fn a_language_map_takes_its_entries_in_place_and_finishes_in_name_order() {
    let key = CompactedKey::unchecked("label");
    let mut object = CompactedObjectBuilder::new();
    for (language, text) in [("fr", "z"), ("en", "a"), ("fr", "y")] {
        let map = object.language_map(&key).expect("the key holds a language map");
        add_value(
            map,
            &CompactedKey::unchecked(language),
            Compacted::String(Arc::from(text)),
            ArrayForm::Collapsed,
        );
    }
    object.insert(Arc::from("id"), Compacted::Null);
    let rendered = serde_json::to_string(&Compacted::Object(object.finish())).expect("the object renders");

    pretty_assertions::assert_eq!(rendered, r#"{"id":null,"label":{"en":"a","fr":["z","y"]}}"#);
}

#[test]
fn a_language_map_read_as_a_member_is_closed_and_reopened_for_the_next_entry() {
    let key = CompactedKey::unchecked("label");
    let mut object = CompactedObjectBuilder::new();
    let map = object.language_map(&key).expect("the key holds a language map");
    add_value(map, &CompactedKey::unchecked("fr"), Compacted::String(Arc::from("z")), ArrayForm::Collapsed);
    assert!(object.only_member().is_none());
    assert!(matches!(object.get_mut("label"), Some(Compacted::Object(map)) if map.len() == 1));
    assert!(object.only_member().is_some_and(|(name, _)| &**name == "label"));
    let map = object.language_map(&key).expect("the key still holds an object");
    add_value(map, &CompactedKey::unchecked("en"), Compacted::String(Arc::from("a")), ArrayForm::Collapsed);
    let rendered = serde_json::to_string(&Compacted::Object(object.finish())).expect("the object renders");

    pretty_assertions::assert_eq!(rendered, r#"{"label":{"en":"a","fr":"z"}}"#);
}

#[test]
fn a_language_map_is_refused_under_a_key_that_holds_no_object() {
    let key = CompactedKey::unchecked("label");
    let mut object = CompactedObjectBuilder::new();
    object.insert(key.clone(), Compacted::Array(Vec::new()));

    assert!(matches!(object.language_map(&key), Err(Undecidable::CollidingEntry)));
    assert!(matches!(object.finish().get("label"), Some(Compacted::Array(items)) if items.is_empty()));
}
