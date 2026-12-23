//! A source registered for named Attributes offers no Scope, and is not asked for one.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    forwarded_query::query_values,
    grouped_averages::expect_averages,
    namespace::Namespace,
    recording_relay::RecordingRelay,
    room_readings::Room,
    scoped_speeds::SCOPES,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo};

/// Pins: over a Room a second broker holds whole, with the speeds 10, 20 and 30 and a Scope from 08:00 on, and is
/// registered for the Property speed of, Retrieve and Query as `groupedValues` avg by scope answer 20 under `@none`, and
/// every request to the second broker names the Attribute speed
/// Clause: 4.3.6.1, 4.18, 4.5.19, 5.7.3.4, 5.7.4.4, 5.2.10
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. What a
/// registration does not offer isn't there for a listing either, which holds no Scope of such a Room
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9643_a_source_registered_for_named_attributes_is_asked_for_no_scope() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker, second) = (broker::front()?, broker::client(BrokerRole::Edge)?);
    let relay = RecordingRelay::start(BrokerRole::Edge)?;
    let rooms = EntityInfo::new(namespace.entity_type("Room")?).with_id_pattern(namespace.id_pattern("Room")?);
    let registration = CSourceRegistration::builder(relay.endpoint().clone())
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder().entities([rooms]).property_names(["speed"]).build()?])
        .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let room = Room::of(&namespace, 1)?;
    hold(&second, &room, &format!("{SPEEDS}, {SCOPES}")).await?;
    expect_averages(&broker, &room, "scope", &[("@none", 20.0)]).await?;
    let forwarded = relay.journal().await;
    expect_that!(forwarded, not(is_empty()));
    for request in &forwarded {
        expect_that!(query_values(request, "attrs"), elements_are![eq("speed")], "{}", request.url);
    }
    Ok(())
}
