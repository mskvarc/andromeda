//! A JSON Pointer (RFC 6901) held as the nodes sonic-rs follows.
//!
//! sonic-rs follows a path of keys and array indexes rather than a pointer text, so a test that names a place in a
//! document by its pointer text reads it here. A segment of digits is an array index, as the pointer is followed
//! through an array.

use sonic_rs::{JsonValueMutTrait, PointerNode, Value};

/// The place in `document` the JSON Pointer `pointer` names, for changing it: the whole document for the empty
/// pointer, `None` when nothing is there. sonic-rs's own `pointer_mut` needs at least one node.
pub fn pointed_mut<'d>(document: &'d mut Value, pointer: &str) -> Option<&'d mut Value> {
    let nodes = pointer_nodes(pointer);
    if nodes.is_empty() { Some(document) } else { document.pointer_mut(nodes) }
}

/// The nodes of the JSON Pointer `pointer`, empty for the whole document.
#[must_use]
pub fn pointer_nodes(pointer: &str) -> Vec<PointerNode> {
    pointer
        .split('/')
        .skip(1)
        .map(|segment| {
            let key = segment.replace("~1", "/").replace("~0", "~");
            key.parse::<usize>().map_or_else(|_| PointerNode::from(key.as_str()), PointerNode::from)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::pointer_path::{pointed_mut, pointer_nodes};
    use googletest::prelude::*;
    use sonic_rs::{JsonValueMutTrait, JsonValueTrait, PointerNode, json};

    #[gtest]
    fn a_pointer_reads_as_keys_and_indexes() {
        expect_that!(
            pointer_nodes("/a/0/b"),
            elements_are![eq(&PointerNode::from("a")), eq(&PointerNode::from(0_usize)), eq(&PointerNode::from("b"))]
        );
    }

    #[gtest]
    fn the_empty_pointer_names_the_whole_document() {
        expect_that!(pointer_nodes(""), is_empty());
    }

    #[gtest]
    fn the_escapes_of_a_segment_are_decoded() {
        expect_that!(
            pointer_nodes("/a~1b/~0"),
            elements_are![eq(&PointerNode::from("a/b")), eq(&PointerNode::from("~"))]
        );
    }

    #[gtest]
    fn the_empty_pointer_changes_the_whole_document() {
        let mut document = json!([3, 1, 2]);
        expect_that!(
            pointed_mut(&mut document, "").and_then(|place| place.as_array_mut()).map(|items| items.len()),
            some(eq(3))
        );
    }

    #[gtest]
    fn a_pointer_to_nothing_changes_nothing() {
        let mut document = json!({"data": []});
        expect_that!(pointed_mut(&mut document, "/missing"), none());
    }

    #[gtest]
    fn a_pointer_finds_the_place_it_names() {
        let document = json!({"data": [{"id": "x"}, {"id": "y"}]});
        expect_that!(document.pointer(pointer_nodes("/data/1/id")).and_then(JsonValueTrait::as_str), some(eq("y")));
    }
}
