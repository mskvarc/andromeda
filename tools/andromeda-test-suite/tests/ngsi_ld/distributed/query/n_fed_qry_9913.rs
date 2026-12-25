//! A Scope a Context Source failed to answer takes no Entity out of a split temporal `EntityMap`.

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
    http::{headers::Accept, operation::EntityMapRequest},
    model::{
        NgsiLdMediaType,
        Property,
        Scope,
        evolution::{ScopeInstance, TemporalEntity},
    },
    query::{EntitySplitting, scope_query::ScopeQuery, temporal_query},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over Vehicle 1 at a Context Source, in the Scope /Madrid since the day before the window and with a speed inside it, a
/// split Query Temporal Evolution of Entities with a `scopeQ` for /Madrid creates an `EntityMap` that lists it. While the
/// source answers the window and fails the request for the Scope in force with 500, a page under the map answers nothing,
/// with an `NGSILD-Warning`, and the map keeps the Vehicle. The page after answers it again
/// Clause: 4.3.6.7, 5.5.9.3, 5.7.4.4, 4.18
/// Recorded: clause 4.3.6.7 removes what does "not match the filters at the time of checking", and a Scope that was not
/// answered was not checked
#[gtest]
#[tokio::test]
async fn n_fed_qry_9913_a_scope_a_source_failed_to_answer_costs_the_map_no_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle = namespace.urn("Vehicle", 1)?;
    let evolution = || TemporalEntity::builder().id(vehicle.clone()).entity_type(vehicle_type.clone());
    let speed = Property::builder(60).observed_at("2026-11-06T08:00:00Z".parse()?);
    let in_the_window = evolution().property("speed", speed).build()?;
    let in_madrid = ScopeInstance::new("/Madrid".parse::<Scope>()?).with_observed_at("2026-11-05T08:00:00Z".parse()?);
    let in_force = evolution().scope(in_madrid).build()?;
    let asked = || SourceRequest::new(Method::GET, "/ngsi-ld/v1/temporal/entities").query_containing("type", &vehicle_type);
    // The Scope in force is the latest one before the window ends, and the window is asked for without `lastN`.
    let scope_in_force = || asked().query("lastN", 1);
    source
        .answer_when(asked().without_query("lastN"), source_answer::temporal_entities(&[in_the_window]))
        .await?;
    source
        .answer_when(scope_in_force().priority(7), source_answer::temporal_entities(&[in_force]))
        .await?;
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
    let scope_q: ScopeQuery = "/Madrid".parse()?;
    let query = || {
        temporal
            .query(temporal_query::after(from))
            .entity_type(&vehicle_type)
            .scope_q(scope_q.clone())
            .split_entities(EntitySplitting::Split)
    };
    let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
    expect_that!(created.items(), len(eq(1)));
    let map = created.entity_map().valid().or_fail()?;
    let map_id = map.id().or_fail()?;
    let reused = EntityMapRequest::reuse(map.clone());

    // The Scopes placed and the Scopes removed before the window ends are asked for apart.
    for _ in 0..2 {
        source
            .answer_once(&scope_in_force().priority(1), source_answer::status(StatusCode::INTERNAL_SERVER_ERROR))
            .await?;
    }
    let page = query().entity_map(&reused).send().await?;
    expect_that!(page.items(), is_empty());
    expect_that!(page.warnings(), present());
    let listed = reading.entity_maps().retrieve(&map_id).send().await?;
    expect_that!(listed.entity_map.contains_key(&vehicle), eq(true));

    let page = query().entity_map(&reused).send().await?;
    expect_that!(page.items(), len(eq(1)));
    Ok(())
}
