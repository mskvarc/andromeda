//! A projection leaving a merged entity no member answers none of it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    problem::problem,
    projected_rooms::{Lists, hourly, members, room},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{
        ErrorType,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: with pick=pressure as `aggregatedValues`, Retrieve Temporal Evolution of a Room only broker B holds, without
/// pressure, answers 404 `ResourceNotFound`, and Query Temporal Evolution of Entities with count answers only the Room
/// broker B holds with pressure, counted 1
/// Clause: 5.7.3.4, 5.7.3.5, 5.7.4.5, 4.21, 4.5.19, 6.3.13
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7470_a_projection_leaving_a_merged_entity_no_member_answers_none_of_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let without = room(&room_id, &room_type, 21, 40)?;
    broker_b.temporal().create_or_update(&without).send().await?.created()?;
    let with = TemporalEntity::builder()
        .id(namespace.urn("Room", 2)?)
        .entity_type(room_type.clone())
        .property("pressure", Property::builder(1013).observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    broker_b.temporal().create_or_update(&with).send().await?.created()?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let pick = Lists::picking("pressure")?.pick;
    let emptied = broker
        .with_responses()
        .with_accept(Accept::any())
        .temporal()
        .retrieve_projected_aggregated(&room_id)
        .selection(hourly(AggregationMethod::TotalCount)?)
        .maybe_pick(pick.clone())
        .send()
        .await;
    expect_that!(&emptied, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound));
    let page = broker
        .with_accept(Accept::any())
        .temporal()
        .query_projected_aggregated(hourly(AggregationMethod::TotalCount)?)
        .entity_type(&room_type)
        .maybe_pick(pick)
        .count(ResultsCount::Include)
        .send()
        .await?;
    expect_that!(page.total(), some(eq(1)));
    expect_that!(page.items(), len(eq(1)));
    expect_that!(members(page.items().first().or_fail()?), elements_are![eq(&"pressure")]);
    Ok(())
}
