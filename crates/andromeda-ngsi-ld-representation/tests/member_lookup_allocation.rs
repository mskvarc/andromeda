//! The allocations of finding one member of an object by name, read as text
//! and as bounded text, in an object of 50 and of 100 members, the member
//! asked for written last.
//!
//! The counts are those of the second lookup; the measurement counts the
//! allocations of the calling thread alone, so the other tests of the binary
//! do not disturb it. A change that moves a count updates its pinned figure in
//! the same change.

use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, bounded_piece::BoundedPiece},
    value_budget::ValueBudget,
};
use std::num::NonZeroUsize;

/// Allocations finding the last member of the object of 50 and of 100
/// members, as text and as bounded text.
const MEMBER_LOOKUP_ALLOCATIONS: [[u64; 2]; 2] = [[0, 0], [0, 0]];

/// An object of `members` members, the last named `last`.
fn object(members: usize) -> String {
    let written = (0..members)
        .map(|member| match member {
            last if last + 1 == members => format!(r#""last": "{member}""#),
            other => format!(r#""m{other}": {other}"#),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{{written}}}")
}

/// The allocations of the second lookup of `last` in `node`, which finds the
/// string `expected`.
fn counted<'n, N: CompactNode<'n>>(node: N, expected: &str) -> u64 {
    let mut found = node.member("last");
    let measured = allocation_counter::measure(|| found = node.member("last"));
    assert_eq!(found.and_then(CompactNode::text).as_deref(), Some(expected));
    measured.count_total
}

#[test]
fn finding_a_member_by_name_makes_the_pinned_allocations() {
    let values = ValueBudget::new(JsonValueLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")));
    let positions = GeometryPositionLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit"));
    let counts = [50, 100].map(|members| {
        let text = object(members);
        let piece = JsonPiece::new(&text);
        let expected = (members - 1).to_string();
        [counted(piece, &expected), counted(BoundedPiece::new(piece, positions, &values), &expected)]
    });
    assert_eq!(counts, MEMBER_LOOKUP_ALLOCATIONS);
}
