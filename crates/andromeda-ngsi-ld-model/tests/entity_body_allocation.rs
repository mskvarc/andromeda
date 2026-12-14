//! The allocations of reading an admitted Entity body into the typed model,
//! as the request extraction reads it once its context is admitted: each
//! body read at two sizes, N and 2N attributes, ordinates or values, so the
//! cost per member is pinned along with the fixed cost.
//!
//! The counts are those of the second read of each body; the first warms every
//! cache. The measurement counts the allocations of the calling thread alone,
//! so the other tests of the binary do not disturb it. A change that moves a
//! count updates its pinned figure in the same change.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_model::{
    attribute::instance::AttributeValue,
    entity::Entity,
    request_body::{DecodeBounds, read_piece_within_bounds, read_within_bounds},
    request_body_fixture::{BodyContext, OrdinateSpelling, entity_body, json_property_body, polygon_body, user_context_terms},
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::context_terms::ContextTerms;
use std::num::NonZeroUsize;

/// The attributes of the smaller Entity body.
const ATTRIBUTES: usize = 50;

/// The positions of the smaller Polygon, 10,000 ordinates.
const POSITIONS: usize = 5_000;

/// The values of the smaller `JsonProperty`.
const JSON_VALUES: usize = 1_000;

/// Allocations reading the Entity body of 50 and of 100 attributes under the
/// Core @context.
const CORE_ENTITY_BODY_ALLOCATIONS: [u64; 2] = [323, 627];

/// Allocations reading the Entity body of 50 and of 100 attributes under the
/// user @context that gives `a0` a container.
const USER_CONTEXT_ENTITY_BODY_ALLOCATIONS: [u64; 2] = [324, 628];

/// Allocations reading the Polygon of 10,000 and of 20,000 fractional
/// ordinates.
const FRACTIONAL_POLYGON_BODY_ALLOCATIONS: [u64; 2] = [42, 44];

/// Allocations reading the Polygon of 10,000 and of 20,000 integral
/// ordinates.
const INTEGRAL_POLYGON_BODY_ALLOCATIONS: [u64; 2] = [42, 44];

/// Allocations reading the `JsonProperty` of 1,000 and of 2,000 values, among
/// them the text its literal is written into: the strings it writes with
/// escapes are spelled again, so the literal's text differs from the text
/// read.
const JSON_PROPERTY_BODY_ALLOCATIONS: [u64; 2] = [22, 23];

/// Allocations reading the Entity body of 50 and of 100 multi-attributes of
/// two instances each.
const MULTI_ATTRIBUTE_BODY_ALLOCATIONS: [u64; 2] = [673, 1_327];

/// Allocations reading the Entity body of 50 and of 100 attributes under the
/// Core @context from the one JSON value its admission found: one fewer than
/// reading it from text nothing checked, whose check keeps the containers it
/// is inside on the heap.
const ADMITTED_ENTITY_BODY_ALLOCATIONS: [u64; 2] = [322, 626];

/// The decode bounds of the default request limits: 1,000,000 geometry
/// positions and 1,000,000 entity values.
const fn default_bounds() -> DecodeBounds {
    let million = NonZeroUsize::new(1_000_000).expect("a positive limit");
    DecodeBounds::new(GeometryPositionLimit::new(million), JsonValueLimit::new(million))
}

/// The Entity `text` reads into under `terms`, and the allocations of
/// reading it a second time.
fn counted_read(text: &str, terms: &ContextTerms) -> (Entity<AttributeValue>, u64) {
    let read = || read_within_bounds::<Entity<AttributeValue>>(text.as_bytes(), terms.reading(), default_bounds()).expect("the body reads");
    drop(read());
    let mut entity = None;
    let measured = allocation_counter::measure(|| entity = Some(read()));
    (entity.expect("the read ran"), measured.count_total)
}

/// The allocations of reading the Entity bodies of `ATTRIBUTES` and twice as
/// many attributes written under `context`, read under `terms`.
fn entity_body_counts(context: BodyContext, terms: &ContextTerms) -> [u64; 2] {
    [ATTRIBUTES, 2 * ATTRIBUTES].map(|attributes| {
        let (entity, allocations) = counted_read(&entity_body(attributes, context).expect("the body is written"), terms);
        assert_eq!(entity.attrs.len(), attributes);
        allocations
    })
}

/// The allocations of reading the Polygon bodies of `POSITIONS` and twice as
/// many positions spelled as `spelling`.
fn polygon_body_counts(spelling: OrdinateSpelling) -> [u64; 2] {
    [POSITIONS, 2 * POSITIONS].map(|positions| {
        let (entity, allocations) = counted_read(
            &polygon_body(positions, spelling).expect("the body is written"),
            ContextTerms::keyword_spellings(),
        );
        assert!(entity.location.is_some(), "the Polygon is read as the location");
        allocations
    })
}

#[test]
fn reading_an_entity_body_under_the_core_context_makes_the_pinned_allocations() {
    assert_eq!(
        entity_body_counts(BodyContext::Core, ContextTerms::keyword_spellings()),
        CORE_ENTITY_BODY_ALLOCATIONS
    );
}

#[test]
fn reading_an_entity_body_under_a_user_context_with_a_container_makes_the_pinned_allocations() {
    assert_eq!(
        entity_body_counts(BodyContext::User, &user_context_terms()),
        USER_CONTEXT_ENTITY_BODY_ALLOCATIONS
    );
}

#[test]
fn reading_a_polygon_of_fractional_ordinates_makes_the_pinned_allocations() {
    assert_eq!(polygon_body_counts(OrdinateSpelling::Fractional), FRACTIONAL_POLYGON_BODY_ALLOCATIONS);
}

#[test]
fn reading_a_polygon_of_integral_ordinates_makes_the_pinned_allocations() {
    assert_eq!(polygon_body_counts(OrdinateSpelling::Integral), INTEGRAL_POLYGON_BODY_ALLOCATIONS);
}

#[test]
fn reading_a_json_property_body_makes_the_pinned_allocations() {
    let counts = [JSON_VALUES, 2 * JSON_VALUES].map(|values| {
        let (entity, allocations) = counted_read(&json_property_body(values).expect("the body is written"), ContextTerms::keyword_spellings());
        assert_eq!(entity.attrs.len(), 1);
        allocations
    });
    assert_eq!(counts, JSON_PROPERTY_BODY_ALLOCATIONS);
}

#[test]
fn reading_an_entity_body_of_multi_attributes_makes_the_pinned_allocations() {
    let counts = [ATTRIBUTES, 2 * ATTRIBUTES].map(|attributes| {
        let members = (0..attributes)
            .map(|attribute| {
                format!(
                    r#","speed{attribute}":[{{"type":"Property","value":{attribute},"datasetId":"urn:ngsi-ld:Dataset:a"}},{{"type":"Property","value":1.5,"datasetId":"urn:ngsi-ld:Dataset:b"}}]"#
                )
            })
            .collect::<Vec<_>>()
            .concat();
        let text = format!(r#"{{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle"{members}}}"#);
        let (entity, allocations) = counted_read(&text, ContextTerms::keyword_spellings());
        assert_eq!(entity.attrs.len(), attributes);
        allocations
    });
    assert_eq!(counts, MULTI_ATTRIBUTE_BODY_ALLOCATIONS);
}

#[test]
fn reading_an_admitted_entity_body_from_its_piece_makes_the_pinned_allocations() {
    let counts = [ATTRIBUTES, 2 * ATTRIBUTES].map(|attributes| {
        let text = entity_body(attributes, BodyContext::Core).expect("the body is written");
        let terms = ContextTerms::keyword_spellings();
        let read = || read_piece_within_bounds::<Entity<AttributeValue>>(JsonPiece::new(&text), terms.reading(), default_bounds()).expect("the body reads");
        let checked = read_within_bounds::<Entity<AttributeValue>>(text.as_bytes(), terms.reading(), default_bounds()).expect("the body reads");
        assert_eq!(format!("{:?}", read()), format!("{checked:?}"));
        let mut entity = None;
        let measured = allocation_counter::measure(|| entity = Some(read()));
        assert_eq!(entity.map(|entity| entity.attrs.len()), Some(attributes));
        measured.count_total
    });
    assert_eq!(counts, ADMITTED_ENTITY_BODY_ALLOCATIONS);
}
