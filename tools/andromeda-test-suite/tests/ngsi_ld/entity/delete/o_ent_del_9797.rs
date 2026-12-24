//! A scope is removed from an entity whose temporal evolution was deleted before.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Done, problem::problem, room_readings::Room, scope_deletion::delete_scope};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, ErrorType, NgsiLdMediaType, Property, ScopeChange},
};
use std::slice::from_ref;

/// Pins: over five Rooms created with the scope `/North` and the temperature 1, whose Temporal Evolutions Delete
/// Temporal Evolution removed, Delete Entity of the first and Batch Entity Delete of the second answer 204 and leave
/// both 404 `ResourceNotFound`; Delete Attribute of the `scope` of the third, Merge Entity with the `scope` null of the
/// fourth and Replace Entity of the fifth with the temperature 1 alone answer 204 and leave the three without a scope;
/// and the Temporal Evolution of each is still 404 `ResourceNotFound`
/// Clause: 4.18, 5.6.5, 5.6.6, 5.6.10, 5.6.16, 5.6.17, 5.6.18
/// Recorded: clause 4.3.1 leaves it to the broker whether a Core API write updates the Temporal Evolution ("should
/// consider updating"); clause 4.18 has a Scope valid "from the time it has been set until the time it has been
/// explicitly removed", and an evolution that was deleted holds none to end
#[gtest]
#[tokio::test]
async fn o_ent_del_9797_a_scope_is_removed_from_an_entity_whose_temporal_evolution_is_gone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let mut ids = Vec::new();
    for number in 1..=5 {
        let room = Room::of(&namespace, number)?;
        let entity = Entity::builder()
            .id(room.id.clone())
            .entity_type(room.entity_type)
            .scope("/North")
            .property("temperature", Property::builder(1))
            .build()?;
        broker.entities().create(&entity).send().await?.done()?;
        broker.temporal().delete(&room.id).send().await?;
        ids.push(room.id);
    }
    let [deleted, batch_deleted, unscoped, merged, replaced] = ids.as_slice() else {
        return fail!("five Rooms were created");
    };
    broker.entities().delete(deleted).send().await?.done()?;
    broker.entities().batch_delete(from_ref(batch_deleted)).send().await?.done()?;
    expect_that!(delete_scope(&broker, unscoped).await?.status(), eq(StatusCode::NO_CONTENT));
    let fragment = EntityFragment::builder().scope(ScopeChange::Delete).build()?;
    broker.entities().merge(merged, &fragment).send().await?.done()?;
    let replacement = Entity::builder()
        .id(replaced.clone())
        .entity_type(namespace.entity_type("Room")?)
        .property("temperature", Property::builder(1))
        .build()?;
    broker.entities().replace(&replacement).send().await?.done()?;

    let reader = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    for id in [deleted, batch_deleted] {
        let answer = reader.entities().retrieve(id).send().await;
        expect_that!(&answer, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound), "{id}");
    }
    for id in [unscoped, merged, replaced] {
        let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(id).send().await?;
        expect_that!(retrieved.body().scope, none(), "{id}");
    }
    for id in &ids {
        let answer = reader.temporal().retrieve(id).send().await;
        expect_that!(&answer, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound), "{id}");
    }
    Ok(())
}
