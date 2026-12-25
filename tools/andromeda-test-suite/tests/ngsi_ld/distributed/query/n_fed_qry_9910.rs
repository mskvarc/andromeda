//! A temporal follow-up over another window takes no Entity out of its `EntityMap`.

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
use http::Method;
use ngsi_ld::{
    http::{headers::Accept, operation::EntityMapRequest},
    model::{EntityId, NgsiLdMediaType, Output, Property, evolution::TemporalEntity},
    query::{EntitySplitting, q, temporal_query},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// The identifiers of `page`, in its order.
fn ids(page: &[TemporalEntity<Output>]) -> Vec<EntityId> {
    page.iter().map(|vehicle| vehicle.id.clone()).collect()
}

/// Pins: over Vehicle 1 stored here and Vehicle 2 at a Context Source, both with a speed observed on 2026-11-06 alone, Query
/// Temporal Evolution of Entities after that morning creates an `EntityMap` of the two. Under the map the same query after
/// 2026-11-07 answers nothing, and the first one again answers both. Once the source holds Vehicle 2 no more, the later
/// window leaves it in the map and the first one takes it out. With `splitEntities` false and true
/// Clause: 5.5.14, 4.3.6.7
/// Recorded: clause 5.5.14 excepts "the temporal query" from what a follow-up repeats, and has the Entities removed "that do
/// not match the filters of the query"
#[gtest]
#[tokio::test]
async fn n_fed_qry_9910_another_window_takes_no_entity_out_of_the_map() -> Result<()> {
    let own = "2026-11-06T00:00:00Z".parse()?;
    let later = "2026-11-07T00:00:00Z".parse()?;
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let vehicles = [namespace.urn("Vehicle", 1)?, namespace.urn("Vehicle", 2)?];
        let mut evolutions = Vec::new();
        for vehicle in &vehicles {
            evolutions.push(
                TemporalEntity::builder()
                    .id(vehicle.clone())
                    .entity_type(vehicle_type.clone())
                    .property("speed", Property::builder(60).observed_at("2026-11-06T08:00:00Z".parse()?))
                    .build()?,
            );
        }
        broker.temporal().create_or_update(&evolutions[0]).send().await?.created()?;
        let asked = |time_at: &str| {
            SourceRequest::new(Method::GET, "/ngsi-ld/v1/temporal/entities")
                .query_containing("type", &vehicle_type)
                .query_containing("timeAt", time_at)
        };
        source
            .answer_when(asked("2026-11-06").priority(5), source_answer::temporal_entities(&evolutions[1..]))
            .await?;
        source.answer_when(asked("2026-11-07"), source_answer::temporal_entities(&[])).await?;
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
        let query = |from| {
            temporal
                .query(temporal_query::after(from))
                .entity_type(&vehicle_type)
                .q(q::attr("speed").gt(50))
                .split_entities(splitting)
        };
        let created = query(own).entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(ids(created.items()), container_eq(vehicles.clone()), "{splitting:?}");
        let map = created.entity_map().valid().or_fail()?;
        let map_id = map.id().or_fail()?;
        let reused = EntityMapRequest::reuse(map.clone());

        let page = query(later).entity_map(&reused).send().await?;
        expect_that!(page.items(), is_empty(), "{splitting:?}");
        let page = query(own).entity_map(&reused).send().await?;
        expect_that!(ids(page.items()), container_eq(vehicles.clone()), "{splitting:?}");

        source
            .answer_when(asked("2026-11-06").priority(1), source_answer::temporal_entities(&[]))
            .await?;
        for (from, is_listed) in [(later, true), (own, false)] {
            query(from).entity_map(&reused).send().await?;
            let listed = reading.entity_maps().retrieve(&map_id).send().await?;
            expect_that!(listed.entity_map.contains_key(&vehicles[0]), eq(true), "{splitting:?}, {from:?}");
            expect_that!(listed.entity_map.contains_key(&vehicles[1]), eq(is_listed), "{splitting:?}, {from:?}");
        }
    }
    Ok(())
}
