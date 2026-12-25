//! A source that fails for a page costs a temporal `EntityMap` none of the histories it holds.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    header_matcher::present,
    namespace::Namespace,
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
    model::{Property, evolution::TemporalEntity},
    query::{EntitySplitting, temporal_query},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over the speeds of Vehicle 1 at source a and of Vehicle 2 at source b, Query Temporal Evolution of Entities under
/// an `EntityMap` of the two answers Vehicle 1 and an `NGSILD-Warning` while source b answers 500, and both once it answers
/// again, one to a page, with `splitEntities` false and true
/// Clause: 4.3.6.7, 5.5.14, 5.7.4.4, 6.3.13, 6.3.17
/// Recorded: clause 4.3.6.7 removes what does "not match the filters at the time of checking", and a source that failed
/// has checked nothing
#[gtest]
#[tokio::test]
async fn n_fed_tmp_9901_a_failing_source_costs_the_temporal_map_no_history() -> Result<()> {
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let vehicles = [namespace.urn("Vehicle", 1)?, namespace.urn("Vehicle", 2)?];
        let asked = |name: &str, priority| {
            SourceRequest::new(Method::GET, &format!("/{name}/ngsi-ld/v1/temporal/entities"))
                .query_containing("type", format!("Vehicle_{namespace}"))
                .priority(priority)
        };
        // The registrations are deleted when a round ends: a forward to one left behind fails at its endpoint. Neither sets
        // a cooldown, so a source that failed is asked again.
        let mut registrations = Vec::new();
        for ((number, name), vehicle) in [(1, "a"), (2, "b")].into_iter().zip(&vehicles) {
            let evolution = TemporalEntity::builder()
                .id(vehicle.clone())
                .entity_type(vehicle_type.clone())
                .property("speed", Property::builder(50).observed_at("2026-11-06T08:00:00Z".parse()?))
                .build()?;
            source.answer_when(asked(name, 5), source_answer::temporal_entities(&[evolution])).await?;
            let id = namespace.registration_id(number)?;
            let registration = CSourceRegistration::builder(source.endpoint(name)?)
                .id(id.clone())
                .information([RegistrationInfo::builder()
                    .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
                    .build()?])
                .mode(RegistrationMode::Inclusive)
                .operations([DistributedOperation::QueryTemporal])
                .build()?;
            broker.registrations().register(&registration).send().await?;
            registrations.push(Cleanup::of(&broker).registration(&id));
        }

        let reading = broker.with_accept(Accept::any());
        let temporal = reading.temporal();
        let from = "2026-11-06T00:00:00Z".parse()?;
        let query = || {
            temporal
                .query(temporal_query::after(from))
                .entity_type(&vehicle_type)
                .split_entities(splitting)
                .count(ResultsCount::Include)
        };
        let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(created.total(), some(eq(2)), "{splitting:?}");
        let reused = EntityMapRequest::reuse(created.entity_map().valid().or_fail()?.clone());

        source
            .answer_once(&asked("b", 1), source_answer::status(StatusCode::INTERNAL_SERVER_ERROR))
            .await?;
        let page = query().entity_map(&reused).send().await?;
        let answered: Vec<_> = page.items().iter().map(|vehicle| &vehicle.id).collect();
        expect_that!(answered, container_eq([&vehicles[0]]), "{splitting:?}, while source b fails");
        expect_that!(page.warnings(), present(), "{splitting:?}, while source b fails");
        for (offset, vehicle) in (0..).zip(&vehicles) {
            let page = query().limit(1).offset(offset).entity_map(&reused).send().await?;
            let answered: Vec<_> = page.items().iter().map(|vehicle| &vehicle.id).collect();
            expect_that!(answered, container_eq([vehicle]), "{splitting:?}, from {offset}");
            expect_that!(page.total(), some(eq(2)), "{splitting:?}, from {offset}");
        }
    }
    Ok(())
}
