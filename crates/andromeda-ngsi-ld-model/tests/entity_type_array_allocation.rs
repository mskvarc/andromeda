//! The allocations of reading an Entity whose `type` is an array of names from
//! text, as a request body and as an Entity a Context Source answers with:
//! each read with an array of 2 and of 4 names, so the cost per name is
//! pinned along with the fixed cost.
//!
//! The counts are those of the second read of each Entity; the first warms
//! every cache. The measurement counts the allocations of the calling thread
//! alone, so the other tests of the binary do not disturb it. A change that
//! moves a count updates its pinned figure in the same change.

use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::{
    attribute::instance::AttributeValue,
    entity::Entity,
    received::{ReceivedElement, ReceivedEntities},
    request_body::{DecodeBounds, read_within_bounds},
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
use std::num::NonZeroUsize;

/// The names of the smaller `type` array.
const TYPES: usize = 2;

/// Allocations reading the request body whose `type` is an array of 2 and of
/// 4 names: the same for either, each name read where the reader lends it and
/// short enough to be held inline.
const REQUEST_BODY_TYPE_ARRAY_ALLOCATIONS: [u64; 2] = [9, 9];

/// Allocations reading the Context Source's Entity whose `type` is an array of
/// 2 and of 4 names: the same for either, as for the request body.
const CONTEXT_SOURCE_TYPE_ARRAY_ALLOCATIONS: [u64; 2] = [8, 8];

/// An Entity of one Property whose `type` is an array of `types` names.
fn entity_text(types: usize) -> String {
    let names = (0..types).map(|index| format!(r#""Type{index}""#)).collect::<Vec<_>>().join(",");
    format!(r#"{{"id":"urn:ngsi-ld:Building:1","type":[{names}],"name":{{"type":"Property","value":"x"}}}}"#)
}

#[test]
fn reading_a_request_body_whose_type_is_an_array_makes_the_pinned_allocations() {
    let million = NonZeroUsize::new(1_000_000).expect("a positive limit");
    let bounds = DecodeBounds::new(GeometryPositionLimit::new(million), JsonValueLimit::new(million));
    let counts = [TYPES, 2 * TYPES].map(|types| {
        let text = entity_text(types);
        let read = || read_within_bounds::<Entity<AttributeValue>>(text.as_bytes(), ContextReading::keyword_spellings(), bounds).expect("the body reads");
        drop(read());
        let mut entity = None;
        let measured = allocation_counter::measure(|| entity = Some(read()));
        assert_eq!(entity.expect("the read ran").type_.iter().count(), types);
        measured.count_total
    });
    assert_eq!(counts, REQUEST_BODY_TYPE_ARRAY_ALLOCATIONS);
}

#[test]
fn reading_a_context_source_entity_whose_type_is_an_array_makes_the_pinned_allocations() {
    let counts = [TYPES, 2 * TYPES].map(|types| {
        let text = entity_text(types);
        let received = ReceivedEntities::from_entity_slice(text.as_bytes()).expect("the document is an object");
        let [ReceivedElement::Read(written)] = received.0.as_slice() else {
            panic!("the one Entity is received");
        };
        let read = || {
            written
                .entity(ContextReading::keyword_spellings(), JsonValueLimit::new(NonZeroUsize::MAX))
                .expect("the Entity reads")
        };
        drop(read());
        let mut entity = None;
        let measured = allocation_counter::measure(|| entity = Some(read()));
        assert_eq!(entity.expect("the read ran").type_.iter().count(), types);
        measured.count_total
    });
    assert_eq!(counts, CONTEXT_SOURCE_TYPE_ARRAY_ALLOCATIONS);
}
