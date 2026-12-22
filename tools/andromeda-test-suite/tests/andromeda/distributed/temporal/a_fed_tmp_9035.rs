//! A requested String only a source holds refuses an average over the instances asked of it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    projected_rooms::{Lists, room},
    refused_aggregate::expect_ineligible,
    shared_averages::{AskedAverage, expect_average, rooms_at},
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::model::evolution::AggregationMethod;

/// Pins: on a broker whose `federation.query.aggregation` is `instances`, over a Room only a source holds, with a
/// temperature of 21, a humidity and the String name Lab, Retrieve and Query by GET and by POST as `aggregatedValues` avg
/// answer 400 `InvalidRequest` naming name and avg under attrs=name and under pick=id,type,name, and the temperature
/// average 21 without a warning under pick=id,type,temperature
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19.1
/// Recorded: the broker asks the sources for every instance of the window in one round and aggregates them here
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9035_a_requested_string_only_a_source_holds_refuses_an_average_over_its_instances() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Edge)?;
    let source = ContextSource::start().await?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let held = room(&room_id, &room_type, 21, 40)?;
    source
        .answer(
            Method::GET,
            &format!("/a/ngsi-ld/v1/temporal/entities/{room_id}"),
            source_answer::temporal_entity(&held),
        )
        .await?;
    source
        .answer(Method::GET, "/a/ngsi-ld/v1/temporal/entities", source_answer::temporal_entities(&[held]))
        .await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for asked in [
        AskedAverage::naming(vec!["name".parse()?]),
        AskedAverage::under(Lists::picking("id,type,name")?),
    ] {
        expect_ineligible(&broker, (&room_id, &room_type), &asked, AggregationMethod::Avg, "name").await?;
    }
    let picking = AskedAverage::under(Lists::picking("id,type,temperature")?);
    expect_average(&broker, (&room_id, &room_type), &picking, "temperature", 21).await?;
    Ok(())
}
