//! Whether two pieces spell the same JSON value.
//!
//! IETF RFC 8259 section 4 makes an object "an unordered collection", so
//! member order is ignored: the members of two objects are compared in the
//! order of their names, which costs the sorting of each and no search of one
//! for the members of the other. Clause 4.6.3 keeps a number's mathematical
//! value, so numbers compare by value. Arrays are ordered and compare element
//! by element. Admission bounds the nesting, which bounds the recursion.

use crate::piece::{JsonKind, JsonPiece};

// Hand-written: two pieces are equal when the JSON values they spell are, which
// no derive over the text expresses.
impl PartialEq for JsonPiece<'_> {
    fn eq(&self, other: &JsonPiece<'_>) -> bool {
        same_value(*self, *other)
    }
}

impl Eq for JsonPiece<'_> {}

/// Whether `left` and `right` are the same JSON value.
pub(crate) fn same_value(left: JsonPiece<'_>, right: JsonPiece<'_>) -> bool {
    match (left.kind(), right.kind()) {
        (JsonKind::Null, JsonKind::Null) => true,
        (JsonKind::Boolean, JsonKind::Boolean) => left.as_bool() == right.as_bool(),
        (JsonKind::Number, JsonKind::Number) => left.as_number() == right.as_number(),
        (JsonKind::String, JsonKind::String) => left.as_str() == right.as_str(),
        (JsonKind::Array, JsonKind::Array) => match (left.elements(), right.elements()) {
            (Some(left), Some(right)) => left.len() == right.len() && left.into_iter().zip(right).all(|(left, right)| same_value(left, right)),
            (Some(_) | None, Some(_) | None) => false,
        },
        (JsonKind::Object, JsonKind::Object) => match (left.members(), right.members()) {
            (Some(mut left), Some(mut right)) if left.len() == right.len() => {
                // Stable, so a name written twice in text no literal admitted
                // keeps its values in written order on both sides.
                left.sort_by(|(left, _), (right, _)| left.cmp(right));
                right.sort_by(|(left, _), (right, _)| left.cmp(right));
                left.into_iter()
                    .zip(right)
                    .all(|((left_name, left), (right_name, right))| left_name == right_name && same_value(left, right))
            }
            (Some(_) | None, Some(_) | None) => false,
        },
        (
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String | JsonKind::Array | JsonKind::Object,
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String | JsonKind::Array | JsonKind::Object,
        ) => false,
    }
}
