//! A Context Source that answers 404 holds none of the Entities its `EntityMap` entry lists.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    header_matcher::absent,
    namespace::Namespace,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::{
    http::{headers::Accept, operation::EntityMapRequest},
    model::{Entity, ErrorType, NgsiLdMediaType, Property, evolution::TemporalEntity},
    query::{EntitySplitting, temporal_query},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: with Vehicle 1 at a Context Source, Query Entities and Query Temporal Evolution of Entities create an `EntityMap` that
/// lists it. A page under the map answers nothing while the source answers 500, 404 with a `NonexistentTenant`, and 404 with
/// the page of a proxy, and the map keeps the Vehicle. Once it answers 404 with a `ResourceNotFound` or without a body, the
/// page answers nothing, without an `NGSILD-Warning`, and the map lists it no more. With `splitEntities` false and true
/// Clause: 4.3.6.7, 5.5.9.3, 5.5.14, 6.3.17
/// Recorded: clause 6.3.17 has a 404 "not be considered as abnormal behaviour", so it is the answer that nothing is held
#[gtest]
#[tokio::test]
async fn n_fed_qry_9908_a_source_that_answers_404_leaves_the_map() -> Result<()> {
    let from = "2026-11-06T00:00:00Z".parse()?;
    let not_found = |error_type, title| {
        let problem = source_answer::problem_without_detail(error_type, title, Some(404));
        source_answer::problem(StatusCode::NOT_FOUND, &problem)
    };
    for (splitting, nothing_held) in [
        (EntitySplitting::Whole, source_answer::status(StatusCode::NOT_FOUND)),
        (EntitySplitting::Split, not_found(ErrorType::ResourceNotFound, "no Vehicle")),
    ] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let vehicle = namespace.urn("Vehicle", 1)?;
        let current = Entity::output_builder()
            .id(vehicle.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", 60)
            .build()?;
        let evolution = TemporalEntity::builder()
            .id(vehicle.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", Property::builder(60).observed_at("2026-11-06T08:00:00Z".parse()?))
            .build()?;
        let asked = |path: &str| SourceRequest::new(Method::GET, path).query_containing("type", &vehicle_type);
        let (entities_path, evolutions_path) = ("/ngsi-ld/v1/entities", "/ngsi-ld/v1/temporal/entities");
        for (path, held) in [
            (entities_path, source_answer::entities(&[current])),
            (evolutions_path, source_answer::temporal_entities(&[evolution])),
        ] {
            source.answer_once(&asked(path).priority(1), held).await?;
            let page_of_a_proxy = HeaderValue::from_static("text/html");
            for (priority, answer) in [
                (2, source_answer::status(StatusCode::INTERNAL_SERVER_ERROR)),
                (3, not_found(ErrorType::NonexistentTenant, "no tenant")),
                (4, source_answer::text(StatusCode::NOT_FOUND, page_of_a_proxy, "<html>404</html>")),
            ] {
                source.answer_once(&asked(path).priority(priority), answer).await?;
            }
            source.answer_when(asked(path).priority(5), nothing_held.clone()).await?;
        }
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(source.root_endpoint()?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([EntityInfo::new(vehicle_type.clone())]).build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity, DistributedOperation::QueryTemporal])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        let _cleanup = Cleanup::of(&broker).registration(&registration_id);

        let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
        let (entities, temporal) = (reading.entities(), reading.temporal());

        let query = || entities.query().entity_type(&vehicle_type).split_entities(splitting);
        let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(created.items(), len(eq(1)), "{splitting:?}");
        let map = created.entity_map().valid().or_fail()?;
        let map_id = map.id().or_fail()?;
        for (answered, is_listed) in [("500", true), ("no tenant", true), ("a proxy", true), ("404", false)] {
            let page = query().entity_map(&EntityMapRequest::reuse(map.clone())).send().await?;
            expect_that!(page.items(), is_empty(), "{splitting:?} {answered}");
            if answered != "500" {
                expect_that!(page.warnings(), absent(), "{splitting:?} {answered}");
            }
            let listed = reading.entity_maps().retrieve(&map_id).send().await?;
            expect_that!(listed.entity_map.contains_key(&vehicle), eq(is_listed), "{splitting:?} {answered}");
        }

        let query = || temporal.query(temporal_query::after(from)).entity_type(&vehicle_type).split_entities(splitting);
        let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(created.items(), len(eq(1)), "temporal {splitting:?}");
        let map = created.entity_map().valid().or_fail()?;
        let map_id = map.id().or_fail()?;
        for (answered, is_listed) in [("500", true), ("no tenant", true), ("a proxy", true), ("404", false)] {
            let page = query().entity_map(&EntityMapRequest::reuse(map.clone())).send().await?;
            expect_that!(page.items(), is_empty(), "temporal {splitting:?} {answered}");
            if answered != "500" {
                expect_that!(page.warnings(), absent(), "temporal {splitting:?} {answered}");
            }
            let listed = reading.entity_maps().retrieve(&map_id).send().await?;
            expect_that!(listed.entity_map.contains_key(&vehicle), eq(is_listed), "temporal {splitting:?} {answered}");
        }
    }
    Ok(())
}
