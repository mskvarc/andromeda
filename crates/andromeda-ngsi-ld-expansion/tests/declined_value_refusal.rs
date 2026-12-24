//! A Property of millions of numbers under a context the typed walk declines
//! costs the broker a bounded amount of memory (clause 6.3.2).
//!
//! The body stays under the default request value limit of 4,000,000 and is far
//! over the entity value limit of 1,000,000. The walk declines the request, so
//! the JSON-LD processor, which counts nothing, would expand the whole array;
//! the count taken from the typed model refuses the write first. An attribute
//! the walk declines is counted from its written form, and the refusal peaks
//! far below 512 MiB above the entity it reads. An attribute the walk reads,
//! beside one it declines, is counted by the walk, and so is a value held as
//! written under a term that redefines `hasValue`: either refusal peaks no
//! higher than the walk's own refusal of the same numbers.
//!
//! The measurement counts the allocations of the calling thread alone, so the
//! other tests of the binary do not disturb it.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::{expansion_context::ExpansionContext, processor::JsonLdEngine},
};
use andromeda_ngsi_ld_expansion::{
    decline::Decline,
    entity_expansion::EntityExpansion,
    error::ExpansionError,
    normalization::Normalization,
    typed_expander::TypedExpander,
    typed_expansion::TypedExpansion,
};
use andromeda_ngsi_ld_model::{attribute::instance::AttributeValue, entity::Entity, request_body::RequestBody};
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_representation::{compact_node::produced_node::ProducedNode, payload_budget::PayloadBudgetExceeded};
use std::{fmt::Write, num::NonZeroUsize, sync::Arc};
use tokio::runtime::{Builder, Runtime};

/// The default entity value limit.
const ENTITY_VALUES: usize = 1_000_000;

/// Refusing the entity decoded from the body over the limit may peak this far
/// above it.
const REFUSAL_PEAK_BUDGET: u64 = 64 * 1024 * 1024;

/// The bytes refusing through the count of the attributes the walk reads may
/// allocate beyond the walk's own refusal: the attribute it declines and the
/// processor's runtime.
const READ_ATTRIBUTE_PEAK_SLACK: u64 = 1024 * 1024;

/// A body context giving the attribute `v` a scoped context that does not
/// propagate, which the walk declines.
const DECLINING_CONTEXT: &str = r#"[{"v":{"@id":"https://example.org/declined/v","@context":{"@propagate":false}}}]"#;

/// A body context aliasing `@nest`, which the walk declines wherever the alias
/// is written.
const NESTING_CONTEXT: &str = r#"[{"nesting":"@nest"}]"#;

/// An attribute nesting a member under the alias of [`NESTING_CONTEXT`],
/// written before `v`, so the walk declines the request before it reaches `v`.
const NESTED_ATTRIBUTE: &str = r#""nested":{"type":"Property","value":{"nesting":{"level":1}}},"#;

/// A body context defining `held` for `hasValue` with a `@list` container,
/// which redefines the core term, so a value written under it is held as
/// written for the processor.
const HELD_CONTEXT: &str = r#"[{"held":{"@id":"https://uri.etsi.org/ngsi-ld/hasValue","@container":"@list"}}]"#;

/// The numbers the Property `v` of the refused bodies holds: under the
/// default request value limit, far over the entity value limit.
const NUMBERS: usize = 3_900_000;

/// The default entity value limit.
const fn entity_limit() -> JsonValueLimit {
    JsonValueLimit::new(NonZeroUsize::new(ENTITY_VALUES).expect("a positive limit"))
}

/// The processed context of the body context `text`.
fn context(runtime: &Runtime, engine: &JsonLdEngine, text: &str) -> Arc<ExpansionContext> {
    let spec = ContextSpec::from_body(JsonLiteral::admit(text).expect("an admissible context"));
    runtime.block_on(engine.expansion_context(&spec)).expect("the context processes")
}

/// A create body holding `before` and then one Property `v` whose member
/// `value_key` holds `count` numbers.
fn body(before: &str, value_key: &str, count: usize) -> RawJson {
    let mut body = String::with_capacity(count * 8 + 96 + before.len() + value_key.len());
    body.push_str(r#"{"id":"urn:ngsi-ld:Big:1","type":"Big","#);
    body.push_str(before);
    write!(body, r#""v":{{"type":"Property","{value_key}":["#).expect("the member is written");
    for number in 0..count {
        if number > 0 {
            body.push(',');
        }
        write!(body, "{number}").expect("a number is written");
    }
    body.push_str("]}}");
    RawJson::validated(body).expect("the body is JSON")
}

/// The typed Entity `body` decodes into.
fn entity(body: &RawJson) -> Entity<AttributeValue> {
    Entity::<AttributeValue>::from_node(ProducedNode::entity(body.piece())).expect("the body is an Entity")
}

/// The typed Entity `body` decodes into under `context`, a member written
/// under a term redefining its core term held as written.
fn read_entity(context: &ExpansionContext, body: &RawJson) -> Entity<AttributeValue> {
    Entity::<AttributeValue>::from_request_text(body.text().as_bytes(), context.reading()).expect("the body is an Entity")
}

/// Assert that the walk declines `entity` under `context` for `decline`.
fn assert_declined(context: &ExpansionContext, entity: &Entity<AttributeValue>, decline: Decline) {
    let walked = TypedExpander::new(context)
        .bounded_by(entity_limit())
        .entity(entity, Normalization::Entity)
        .expect("the walk declines");
    assert_eq!(walked, TypedExpansion::Declined(decline));
}

/// The peak bytes refusing `entity` under `context` allocates, asserting the
/// refusal names the entity limit.
fn refusal_peak(runtime: &Runtime, engine: &JsonLdEngine, context: Arc<ExpansionContext>, entity: &Entity<AttributeValue>) -> u64 {
    let expansion = EntityExpansion::from_context(engine, context).bounded_by(entity_limit());
    let mut expanded = None;
    let refusal = allocation_counter::measure(|| {
        expanded = Some(runtime.block_on(expansion.entity(entity, Normalization::Entity)));
    });
    let expanded = expanded.expect("the expansion ran").map(|_document| ());
    assert!(
        matches!(&expanded, Err(ExpansionError::PayloadBudget(PayloadBudgetExceeded::EntityJsonValues { limit })) if *limit == entity_limit()),
        "the entity limit refuses the body, got {expanded:?}"
    );
    refusal.bytes_max
}

/// The peak bytes the walk allocates refusing the Property `v` of [`NUMBERS`]
/// numbers written under `value`, read under the core context alone.
fn walk_refusal_peak(runtime: &Runtime, engine: &JsonLdEngine) -> u64 {
    let walked_body = body("", "value", NUMBERS);
    let walked_entity = entity(&walked_body);
    let walked_context = runtime
        .block_on(engine.expansion_context(&ContextSpec::core_only()))
        .expect("the core context processes");
    let mut walked = None;
    let walked_peak = allocation_counter::measure(|| {
        walked = Some(
            TypedExpander::new(&walked_context)
                .bounded_by(entity_limit())
                .entity(&walked_entity, Normalization::Entity),
        );
    })
    .bytes_max;
    assert!(
        matches!(walked, Some(Err(ExpansionError::PayloadBudget(PayloadBudgetExceeded::EntityJsonValues { .. })))),
        "the walk refuses the body"
    );
    walked_peak
}

/// Assert that `peak` is no higher than the walk's own `walked_peak` and
/// [`READ_ATTRIBUTE_PEAK_SLACK`] more.
fn assert_within_walk_peak(peak: u64, walked_peak: u64) {
    assert!(
        peak <= walked_peak + READ_ATTRIBUTE_PEAK_SLACK,
        "refusing the body peaked at {peak} bytes above the entity, over the walk's own {walked_peak} and {READ_ATTRIBUTE_PEAK_SLACK} more"
    );
}

#[test]
fn a_property_of_millions_of_numbers_under_a_declined_context_is_refused_before_the_processor_expands_it() {
    let runtime = Builder::new_current_thread().build().expect("a runtime");
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let context = context(&runtime, &engine, DECLINING_CONTEXT);
    let body = body("", "value", NUMBERS);
    let entity = entity(&body);
    assert_declined(&context, &entity, Decline::NonPropagatedContext);

    let peak = refusal_peak(&runtime, &engine, context, &entity);

    println!("a body of {} bytes: refusing at {peak} bytes above the entity", body.text().len());
    assert!(
        peak < REFUSAL_PEAK_BUDGET,
        "refusing the body peaked at {peak} bytes above the entity, over the {REFUSAL_PEAK_BUDGET} byte budget"
    );
}

#[test]
fn a_property_of_millions_of_numbers_the_walk_reads_beside_an_attribute_it_declines_is_refused_at_the_walk_peak() {
    let runtime = Builder::new_current_thread().build().expect("a runtime");
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let walked_peak = walk_refusal_peak(&runtime, &engine);
    let context = context(&runtime, &engine, NESTING_CONTEXT);
    let body = body(NESTED_ATTRIBUTE, "value", NUMBERS);
    let entity = entity(&body);
    assert_declined(&context, &entity, Decline::UnsupportedKeyword);

    let peak = refusal_peak(&runtime, &engine, context, &entity);

    println!(
        "a body of {} bytes: refusing at {peak} bytes above the entity, the walk at {walked_peak}",
        body.text().len()
    );
    assert_within_walk_peak(peak, walked_peak);
}

#[test]
fn a_property_of_millions_of_numbers_held_under_a_term_redefining_has_value_is_refused_at_the_walk_peak() {
    let runtime = Builder::new_current_thread().build().expect("a runtime");
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let walked_peak = walk_refusal_peak(&runtime, &engine);
    let context = context(&runtime, &engine, HELD_CONTEXT);
    let body = body("", "held", NUMBERS);
    let entity = read_entity(&context, &body);
    assert!(
        matches!(entity.attribute_members().next(), Some((_name, AttributeValue::Single(instance))) if !instance.common().redefined.is_empty()),
        "the Property holds its numbers as written"
    );
    assert_declined(&context, &entity, Decline::RedefinedTerm);

    let peak = refusal_peak(&runtime, &engine, context, &entity);

    println!(
        "a body of {} bytes held as written: refusing at {peak} bytes above the entity, the walk at {walked_peak}",
        body.text().len()
    );
    assert_within_walk_peak(peak, walked_peak);
}
