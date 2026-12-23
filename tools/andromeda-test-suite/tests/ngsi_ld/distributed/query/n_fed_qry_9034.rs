//! A query reads a source on for as long as its pages name a next one, however many of them hold no Entity.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    cursor_pages::answer_by_cursor,
    header_matcher::absent,
    identity_matcher::has_id,
    namespace::Namespace,
    room_readings::{Reading, Room},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::Entity,
    query::temporal_query::TemporalQuery,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: a source answers Room 1 on the first page of Query Entities and of Query Temporal Evolution of Entities, no Room
/// on the next three and Room 2 on the last, each page but the last naming the next in a `Link`. Both queries answer the
/// two Rooms without an `NGSILD-Warning`
/// Clause: 5.7.2.4, 5.7.4.4, 5.5.9.1, 6.3.10, 6.3.17
/// Recorded: a page can hold fewer Entities than were asked for, and the pointer to the next one is what says that the
/// answer goes on
#[gtest]
#[tokio::test]
async fn n_fed_qry_9034_a_query_follows_the_pages_a_source_names_past_empty_ones() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
    let on_pages = [Some(&rooms[0]), None, None, None, Some(&rooms[1])];
    let entities = on_pages
        .into_iter()
        .map(|room| {
            let held = room
                .into_iter()
                .map(|room| {
                    Ok(Entity::output_builder()
                        .id(room.id.clone())
                        .entity_type(room.entity_type.clone())
                        .property("temperature", 20)
                        .build()?)
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(source_answer::entities(&held))
        })
        .collect::<Result<Vec<_>>>()?;
    let evolutions = on_pages
        .into_iter()
        .map(|room| {
            let held = room
                .into_iter()
                .map(|room| room.evolution(&[Reading::new("temperature", 20, 8)]))
                .collect::<Result<Vec<_>>>()?;
            Ok(source_answer::temporal_entities(&held))
        })
        .collect::<Result<Vec<_>>>()?;
    for (path, pages) in [("/a/ngsi-ld/v1/entities", entities), ("/a/ngsi-ld/v1/temporal/entities", evolutions)] {
        answer_by_cursor(&source, SourceRequest::new(Method::GET, path), path, "page", pages).await?;
    }
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.endpoint("a")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(rooms[0].entity_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .operations([DistributedOperation::QueryEntity, DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let reader = broker.with_accept(Accept::any());
    let current = reader.entities().query().entity_type(&rooms[0].entity_type).send().await?;
    expect_that!(current.items(), elements_are![has_id(&rooms[0].id), has_id(&rooms[1].id)]);
    expect_that!(current.warnings(), absent());
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let temporal = reader.temporal().query(window).entity_type(&rooms[0].entity_type).send().await?;
    expect_that!(temporal.items(), elements_are![has_id(&rooms[0].id), has_id(&rooms[1].id)]);
    expect_that!(temporal.warnings(), absent());
    Ok(())
}
