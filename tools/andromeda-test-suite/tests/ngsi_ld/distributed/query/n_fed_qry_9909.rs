//! A temporal `EntityMap` over split Entities sheds the ones whose parts together fail the filters.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    outcome::Upserted,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{headers::Accept, operation::EntityMapRequest},
    model::{EntityId, Input, NgsiLdMediaType, Output, Property, evolution::TemporalEntity},
    query::{EntitySplitting, q, temporal_query},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over Vehicles 1 and 2, the wheels of each stored here and speeds of 60 and 40 at a Context Source, and Vehicles 3 and 4
/// stored here whole with speeds of 70, a split Query Temporal Evolution of Entities with a q for a speed above 50 answers
/// Vehicles 1, 3 and 4 under an `EntityMap` of all four. While the source answers 500 the map keeps them all. A page of
/// one Vehicle under the map then takes Vehicle 2 out, and no other
/// Clause: 5.5.9.3, 4.3.6.7, 5.5.14, 5.7.4.4
/// Recorded: clause 5.5.9.3 has "Entities not or no longer fitting the query" removed "during pagination"
#[gtest]
#[tokio::test]
async fn n_fed_qry_9909_a_split_temporal_map_sheds_what_fails_the_filters() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicles = [
        namespace.urn("Vehicle", 1)?,
        namespace.urn("Vehicle", 2)?,
        namespace.urn("Vehicle", 3)?,
        namespace.urn("Vehicle", 4)?,
    ];
    let holding = |id: &EntityId, attribute: &str, value: i64| -> Result<TemporalEntity<Input>> {
        Ok(TemporalEntity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .property(attribute, Property::builder(value).observed_at("2026-11-06T08:00:00Z".parse()?))
            .build()?)
    };
    for (vehicle, attribute, value) in [
        (&vehicles[0], "wheels", 4),
        (&vehicles[1], "wheels", 6),
        (&vehicles[2], "speed", 70),
        (&vehicles[3], "speed", 70),
    ] {
        broker
            .temporal()
            .create_or_update(&holding(vehicle, attribute, value)?)
            .send()
            .await?
            .created()?;
    }
    let asked = SourceRequest::new(Method::GET, "/ngsi-ld/v1/temporal/entities").query_containing("type", &vehicle_type);
    let there = [holding(&vehicles[0], "speed", 60)?, holding(&vehicles[1], "speed", 40)?];
    source.answer_when(asked.clone().priority(5), source_answer::temporal_entities(&there)).await?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(vehicle_type.clone())]).build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);

    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let temporal = reading.temporal();
    let from = "2026-11-06T00:00:00Z".parse()?;
    let query = || {
        temporal
            .query(temporal_query::after(from))
            .entity_type(&vehicle_type)
            .q(q::attr("speed").gt(50))
            .split_entities(EntitySplitting::Split)
    };
    let ids = |page: &[TemporalEntity<Output>]| page.iter().map(|vehicle| vehicle.id.clone()).collect::<Vec<_>>();
    let moving = [vehicles[0].clone(), vehicles[2].clone(), vehicles[3].clone()];
    let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
    expect_that!(ids(created.items()), container_eq(moving.clone()));
    let map = created.entity_map().valid().or_fail()?;
    let map_id = map.id().or_fail()?;
    let reused = EntityMapRequest::reuse(map.clone());

    source
        .answer_once(&asked.priority(1), source_answer::status(StatusCode::INTERNAL_SERVER_ERROR))
        .await?;
    query().entity_map(&reused).send().await?;
    let listed = reading.entity_maps().retrieve(&map_id).send().await?;
    for vehicle in &vehicles {
        expect_that!(listed.entity_map.contains_key(vehicle), eq(true), "after 500, {vehicle}");
    }

    for (offset, vehicle) in (0..).zip(&moving) {
        let page = query().limit(1).offset(offset).entity_map(&reused).send().await?;
        expect_that!(ids(page.items()), container_eq([vehicle.clone()]), "from {offset}");
        let listed = reading.entity_maps().retrieve(&map_id).send().await?;
        for vehicle in &vehicles {
            expect_that!(
                listed.entity_map.contains_key(vehicle),
                eq(moving.contains(vehicle)),
                "from {offset}, {vehicle}"
            );
        }
    }
    Ok(())
}
