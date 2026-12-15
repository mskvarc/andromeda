//! A user context that does not propagate leaves the core context in force below the entity.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    core_context::core_entry,
    entity_matcher::has_attribute,
    hosted_context::HostedContext,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept},
    model::{Context, ContextEntry, Entity, InlineContext, NgsiLdMediaType},
};

/// Pins: an entity whose body @context names a stored user @context that does not propagate ("@propagate": false),
/// with the core @context written before it, after it or not at all, is created; retrieved with no @context it holds
/// the Property the user @context names with its value, and Query Entities by its type with no @context returns it
/// Clause: 5.5.7, 4.4, 6.3.5
/// Recorded: JSON-LD 1.1 expands each node object below one whose context does not propagate under the context in
/// force before it (JSON-LD 1.1 API, Expansion algorithm step 7); clause 5.5.7 gives the core @context absolute
/// precedence wherever it is written, so the attribute instance reads `type` and `value` as the core @context defines
/// them, and the entity type expands by its vocabulary
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9112_a_user_context_that_does_not_propagate_leaves_the_core_context_in_force_below_the_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let speed = format!("https://test.andromeda/{namespace}/speed");
    let context = Context::Single(ContextEntry::Inline(
        format!(r#"{{"@propagate": false, "speed": "{speed}"}}"#).parse::<InlineContext>()?,
    ));
    let ctx = HostedContext::add(&broker, &context).await?;
    let car_type = namespace.entity_type("Car")?;
    let written_contexts = [
        Context::Multiple(vec![core_entry()?, ctx.entry()?]),
        Context::Single(ctx.entry()?),
        Context::Multiple(vec![ctx.entry()?, core_entry()?]),
    ];
    let mut car_ids = Vec::with_capacity(written_contexts.len());
    for (index, written) in written_contexts.into_iter().enumerate() {
        let car_id = namespace.urn("Car", index)?;
        let car = Entity::builder()
            .id(car_id.clone())
            .entity_type(car_type.clone())
            .property("speed", 1)
            .build()?;
        broker
            .with_context(written)?
            .with_context_delivery(ContextDelivery::LdJsonBody)
            .entities()
            .create(&car)
            .send()
            .await?
            .done()?;
        car_ids.push(car_id);
    }
    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for car_id in &car_ids {
        let retrieved = reader.entities().retrieve(car_id).send().await?;
        expect_that!(retrieved.body(), has_attribute(&speed, property().value(1)));
    }
    let queried = reader.entities().query().entity_type(&car_type).send().await?;
    expect_that!(
        queried.items(),
        unordered_elements_are![has_id(&car_ids[0]), has_id(&car_ids[1]), has_id(&car_ids[2])]
    );
    Ok(())
}
