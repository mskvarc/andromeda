//! The allocations of reading a geometry object from its text member by
//! member: a Point of its `type` and `coordinates` alone, and a Point with 4
//! and 8 foreign members, so the cost per foreign member is pinned along with
//! the fixed cost.
//!
//! The measurement counts the allocations of the calling thread alone, so the
//! other tests of the binary do not disturb it. A change that moves a count
//! updates its pinned figure in the same change.

use andromeda_ngsi_ld_geometry::{geometry_type::GeometryType, written_geometry::WrittenGeometry};

/// The foreign members of the smaller Point.
const FOREIGN_MEMBERS: usize = 4;

/// Allocations reading the Point of its `type` and `coordinates` alone.
const POINT_ALLOCATIONS: u64 = 2;

/// Allocations reading the Point with 4 and with 8 foreign members.
const FOREIGN_MEMBER_ALLOCATIONS: [u64; 2] = [12, 20];

/// The text of a Point carrying `members` foreign members, each holding a
/// number.
fn point_text(members: usize) -> String {
    let foreign = (0..members).map(|index| format!(r#","m{index}":{index}"#)).collect::<Vec<_>>().concat();
    format!(r#"{{"type":"Point","coordinates":[13.5,52.5]{foreign}}}"#)
}

/// The allocations of reading the Point `text` and the foreign members the
/// geometry keeps.
fn counted_read(text: &str) -> (u64, usize) {
    let mut written = None;
    let measured = allocation_counter::measure(|| written = sonic_rs::from_str::<WrittenGeometry>(text).ok());
    let geometry = written.and_then(|written| written.into_geometry().ok());
    assert_eq!(geometry.as_ref().map(|geometry| geometry.form().geometry_type()), Some(GeometryType::Point));
    let kept = geometry
        .as_ref()
        .and_then(|geometry| geometry.members())
        .map_or(0, |members| members.foreign().iter().count());
    (measured.count_total, kept)
}

#[test]
fn reading_a_point_makes_the_pinned_allocations() {
    assert_eq!(counted_read(&point_text(0)), (POINT_ALLOCATIONS, 0));
}

#[test]
fn reading_a_point_with_foreign_members_makes_the_pinned_allocations() {
    let counts = [FOREIGN_MEMBERS, 2 * FOREIGN_MEMBERS].map(|members| {
        let (count, kept) = counted_read(&point_text(members));
        assert_eq!(kept, members);
        count
    });
    assert_eq!(counts, FOREIGN_MEMBER_ALLOCATIONS);
}
