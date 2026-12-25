//! A source that fails for a page costs an `EntityMap` none of the Entities it holds, whole or in part.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    header_matcher::present,
    namespace::Namespace,
    outcome::Done,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, ResultsCount},
    },
    model::{Entity, EntityId, NgsiLdMediaType, Output},
    query::{EntitySplitting, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// The queries of the Vehicles of `namespace` that source `name` gets, answered with `priority`.
fn asked(namespace: &Namespace, name: &str, priority: u8) -> SourceRequest {
    SourceRequest::new(Method::GET, &format!("/{name}/ngsi-ld/v1/entities"))
        .query_containing("type", format!("Vehicle_{namespace}"))
        .priority(priority)
}

/// The identifiers of `entities`, in the order of the page.
fn ids(entities: &[Entity<Output>]) -> Vec<EntityId> {
    entities.iter().map(|entity| entity.id.clone()).collect()
}

/// Pins: over Vehicle 1 at source a, Vehicle 2 at source b, and Vehicle 3 stored here without a speed and at source b with
/// one, Query Entities with a q for a speed above 50 under an `EntityMap` of the three answers Vehicle 1 and an
/// `NGSILD-Warning` while source b answers 500, or with a warning of its own that it left something out, and all three
/// once it answers again, one to a page. The map lists them throughout. When source b answers without Vehicle 2 and
/// without a warning, the map loses that one. With `splitEntities` false and true
/// Clause: 4.3.6.7, 5.5.9.3, 5.5.14, 5.7.2.4, 6.3.13, 6.3.17
/// Recorded: clause 4.3.6.7 removes what does "not match the filters at the time of checking", and a source that failed or
/// left something out has checked nothing for sure
#[gtest]
#[tokio::test]
async fn n_fed_qry_9900_a_failing_source_costs_the_map_no_entity() -> Result<()> {
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let vehicles = [namespace.urn("Vehicle", 1)?, namespace.urn("Vehicle", 2)?, namespace.urn("Vehicle", 3)?];
        let moving = |id: &EntityId| -> Result<Entity<Output>> {
            Ok(Entity::output_builder()
                .id(id.clone())
                .entity_type(vehicle_type.clone())
                .property("speed", 60)
                .build()?)
        };
        let [first, second, third] = &vehicles;
        source
            .answer_when(asked(&namespace, "a", 5), source_answer::entities(&[moving(first)?]))
            .await?;
        source
            .answer_when(asked(&namespace, "b", 5), source_answer::entities(&[moving(second)?, moving(third)?]))
            .await?;
        // The registrations are deleted when a round ends: a forward to one left behind fails at its endpoint. Neither sets
        // a cooldown, so a source that failed is asked again.
        let mut registrations = Vec::new();
        for (number, name) in [(1, "a"), (2, "b")] {
            let id = namespace.registration_id(number)?;
            let registration = CSourceRegistration::builder(source.endpoint(name)?)
                .id(id.clone())
                .information([RegistrationInfo::builder()
                    .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
                    .build()?])
                .mode(RegistrationMode::Inclusive)
                .operations([DistributedOperation::QueryEntity])
                .build()?;
            broker.registrations().register(&registration).send().await?;
            registrations.push(Cleanup::of(&broker).registration(&id));
        }
        let held_here = Entity::builder()
            .id(third.clone())
            .entity_type(vehicle_type.clone())
            .property("colour", "red")
            .build()?;
        broker.entities().create(&held_here).send().await?.done()?;

        let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
        let entities = reading.entities();
        let query = || {
            entities
                .query()
                .entity_type(&vehicle_type)
                .q(q::attr("speed").gt(50))
                .split_entities(splitting)
                .count(ResultsCount::Include)
        };
        let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(ids(created.items()), container_eq(vehicles.clone()), "{splitting:?}");
        let map = created.entity_map().valid().or_fail()?;
        let map_id = map.id().or_fail()?;
        let reused = EntityMapRequest::reuse(map.clone());

        let left_out = source_answer::entities(&[]).insert_header("NGSILD-Warning", r#"199 b "a source behind it did not answer""#);
        for (failure, answer) in [("500", source_answer::status(StatusCode::INTERNAL_SERVER_ERROR)), ("a warning", left_out)] {
            source.answer_once(&asked(&namespace, "b", 1), answer).await?;
            let page = query().entity_map(&reused).send().await?;
            expect_that!(ids(page.items()), container_eq([first.clone()]), "{splitting:?}, {failure}");
            expect_that!(page.warnings(), present(), "{splitting:?}, {failure}");
            let listed = reading.entity_maps().retrieve(&map_id).send().await?;
            for vehicle in &vehicles {
                expect_that!(listed.entity_map.contains_key(vehicle), eq(true), "{splitting:?}, {failure}, {vehicle}");
            }
            for (offset, vehicle) in (0..).zip(&vehicles) {
                let page = query().limit(1).offset(offset).entity_map(&reused).send().await?;
                expect_that!(
                    ids(page.items()),
                    container_eq([vehicle.clone()]),
                    "{splitting:?}, after {failure}, from {offset}"
                );
                expect_that!(page.total(), some(eq(3)), "{splitting:?}, after {failure}, from {offset}");
            }
        }

        source
            .answer_once(&asked(&namespace, "b", 1), source_answer::entities(&[moving(third)?]))
            .await?;
        let page = query().entity_map(&reused).send().await?;
        expect_that!(ids(page.items()), container_eq([first.clone(), third.clone()]), "{splitting:?}");
        let listed = reading.entity_maps().retrieve(&map_id).send().await?;
        expect_that!(
            listed.entity_map.contains_key(second),
            eq(false),
            "{splitting:?}, once source b no longer has it"
        );
    }
    Ok(())
}
