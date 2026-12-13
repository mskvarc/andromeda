//! The allocations of expanding a typed Entity into its written document, as
//! a creation expands it once the transport read the body: each Entity at two
//! sizes, N and 2N attributes, ordinates or values, so the cost per member is
//! pinned along with the fixed cost.
//!
//! The counts are those of the second expansion of each Entity; the first warms
//! every cache. The measurement counts the allocations of the calling thread
//! alone, so the other tests of the binary do not disturb it. A change that
//! moves a count updates its pinned figure in the same change.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::{expansion_context::ExpansionContext, processor::JsonLdEngine},
};
use andromeda_ngsi_ld_expansion::{normalization::Normalization, typed_expander::TypedExpander, typed_expansion::TypedExpansion};
use andromeda_ngsi_ld_model::{
    attribute::instance::AttributeValue,
    entity::Entity,
    request_body::RequestBody,
    request_body_fixture::{BodyContext, OrdinateSpelling, USER_CONTEXT, entity_body, json_property_body, polygon_body},
};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use std::{num::NonZeroUsize, sync::Arc};

/// The attributes of the smaller Entity.
const ATTRIBUTES: usize = 50;

/// The positions of the smaller Polygon, 10,000 ordinates.
const POSITIONS: usize = 5_000;

/// The values of the smaller `JsonProperty`.
const JSON_VALUES: usize = 1_000;

/// Allocations expanding the Entity of 50 and of 100 attributes under the
/// Core @context.
const CORE_ENTITY_EXPANSION_ALLOCATIONS: [u64; 2] = [1_168, 2_320];

/// Allocations expanding the Entity of 50 and of 100 attributes under the
/// user @context that gives `a0` a container.
const USER_CONTEXT_ENTITY_EXPANSION_ALLOCATIONS: [u64; 2] = [1_167, 2_319];

/// Allocations expanding the Polygon of 10,000 and of 20,000 fractional
/// ordinates.
const FRACTIONAL_POLYGON_EXPANSION_ALLOCATIONS: [u64; 2] = [27, 27];

/// Allocations expanding the Polygon of 10,000 and of 20,000 integral
/// ordinates.
const INTEGRAL_POLYGON_EXPANSION_ALLOCATIONS: [u64; 2] = [27, 27];

/// Allocations expanding the `JsonProperty` of 1,000 and of 2,000 values.
const JSON_PROPERTY_EXPANSION_ALLOCATIONS: [u64; 2] = [35, 36];

/// The foreign members of the smaller geometry.
const FOREIGN_MEMBERS: usize = 4;

/// Allocations expanding the Point of 4 and of 8 foreign members.
const FOREIGN_MEMBER_EXPANSION_ALLOCATIONS: [u64; 2] = [50, 69];

/// Allocations expanding the Entity whose one Property value is a string
/// written without an escape, and the one whose value is written with two.
const STRING_VALUE_EXPANSION_ALLOCATIONS: [u64; 2] = [26, 29];

/// The processed context of `spec`, from an engine that loads nothing
/// remote.
async fn expansion_context(spec: &ContextSpec) -> Arc<ExpansionContext> {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    engine.expansion_context(spec).await.expect("the context processes")
}

/// The context the Entity bodies written under `context` are expanded
/// under.
fn spec_of(context: BodyContext) -> ContextSpec {
    match context {
        BodyContext::Core => ContextSpec::core_only(),
        BodyContext::User => ContextSpec::from_body(JsonLiteral::admit(USER_CONTEXT).expect("an admissible context")),
    }
}

/// The allocations of expanding a second time the Entity the body `text`
/// reads into under `context`, bounded by the default entity value limit of
/// 1,000,000.
fn counted_expansion(context: &ExpansionContext, text: &str) -> u64 {
    let entity = Entity::<AttributeValue>::from_request_text(text.as_bytes(), context.terms().reading()).expect("the body reads");
    let typed = TypedExpander::new(context).bounded_by(JsonValueLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")));
    let expand = || typed.entity(&entity, Normalization::Entity).expect("the entity expands");
    drop(expand());
    let mut expanded = None;
    let measured = allocation_counter::measure(|| expanded = Some(expand()));
    match expanded.expect("the expansion ran") {
        TypedExpansion::Expanded(_) => measured.count_total,
        TypedExpansion::Declined(decline) => panic!("the walk expands the entity itself, declined: {decline:?}"),
    }
}

/// The allocations of expanding the Entities of `ATTRIBUTES` and twice as
/// many attributes written under `context`.
async fn entity_expansion_counts(context: BodyContext) -> [u64; 2] {
    let processed = expansion_context(&spec_of(context)).await;
    [ATTRIBUTES, 2 * ATTRIBUTES].map(|attributes| counted_expansion(&processed, &entity_body(attributes, context).expect("the body is written")))
}

/// The allocations of expanding the Polygons of `POSITIONS` and twice as many
/// positions spelled as `spelling`.
async fn polygon_expansion_counts(spelling: OrdinateSpelling) -> [u64; 2] {
    let processed = expansion_context(&ContextSpec::core_only()).await;
    [POSITIONS, 2 * POSITIONS].map(|positions| counted_expansion(&processed, &polygon_body(positions, spelling).expect("the body is written")))
}

#[tokio::test]
async fn expanding_an_entity_under_the_core_context_makes_the_pinned_allocations() {
    assert_eq!(entity_expansion_counts(BodyContext::Core).await, CORE_ENTITY_EXPANSION_ALLOCATIONS);
}

#[tokio::test]
async fn expanding_an_entity_under_a_user_context_with_a_container_makes_the_pinned_allocations() {
    assert_eq!(entity_expansion_counts(BodyContext::User).await, USER_CONTEXT_ENTITY_EXPANSION_ALLOCATIONS);
}

#[tokio::test]
async fn expanding_a_polygon_of_fractional_ordinates_makes_the_pinned_allocations() {
    assert_eq!(
        polygon_expansion_counts(OrdinateSpelling::Fractional).await,
        FRACTIONAL_POLYGON_EXPANSION_ALLOCATIONS
    );
}

#[tokio::test]
async fn expanding_a_polygon_of_integral_ordinates_makes_the_pinned_allocations() {
    assert_eq!(
        polygon_expansion_counts(OrdinateSpelling::Integral).await,
        INTEGRAL_POLYGON_EXPANSION_ALLOCATIONS
    );
}

/// Reading the string `say hi there` borrows it from the text, and the
/// expanded value holds a copy inline, with no allocation. Reading
/// `say \"hi\" there` unescapes it into the reader's buffer, which grows twice
/// for this text, and copies it out into a string, which the expanded value
/// holds inline and frees: three allocations. The two Entities differ by three
/// allocations while the value is read once, and each further read adds
/// three.
#[tokio::test]
async fn a_string_value_written_with_an_escape_is_read_once() {
    let processed = expansion_context(&ContextSpec::core_only()).await;
    let counts = [
        r#"{"id":"urn:ngsi-ld:Note:1","type":"Note","text":{"type":"Property","value":"say hi there"}}"#,
        r#"{"id":"urn:ngsi-ld:Note:1","type":"Note","text":{"type":"Property","value":"say \"hi\" there"}}"#,
    ]
    .map(|text| counted_expansion(&processed, text));
    assert_eq!(counts, STRING_VALUE_EXPANSION_ALLOCATIONS);
}

#[tokio::test]
async fn expanding_a_json_property_makes_the_pinned_allocations() {
    let processed = expansion_context(&ContextSpec::core_only()).await;
    let counts = [JSON_VALUES, 2 * JSON_VALUES].map(|values| counted_expansion(&processed, &json_property_body(values).expect("the body is written")));
    assert_eq!(counts, JSON_PROPERTY_EXPANSION_ALLOCATIONS);
}

/// The body of an Entity whose `GeoProperty` is a Point carrying `members`
/// foreign members, each holding a number.
fn foreign_member_body(members: usize) -> String {
    let foreign = (0..members).map(|index| format!(r#","m{index}":{index}"#)).collect::<Vec<_>>().concat();
    format!(r#"{{"id":"urn:ngsi-ld:Parcel:1","type":"Parcel","area":{{"type":"GeoProperty","value":{{"type":"Point","coordinates":[1,2]{foreign}}}}}}}"#)
}

#[tokio::test]
async fn expanding_a_geometry_with_foreign_members_makes_the_pinned_allocations() {
    let processed = expansion_context(&ContextSpec::core_only()).await;
    let counts = [FOREIGN_MEMBERS, 2 * FOREIGN_MEMBERS].map(|members| counted_expansion(&processed, &foreign_member_body(members)));
    assert_eq!(counts, FOREIGN_MEMBER_EXPANSION_ALLOCATIONS);
}
