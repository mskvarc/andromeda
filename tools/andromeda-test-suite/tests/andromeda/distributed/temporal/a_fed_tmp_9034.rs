//! An entity whose parts disagree in unit code refuses the aggregate of every instance the sources answered.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    outcome::Upserted,
    projected_rooms::Lists,
    refused_aggregate::expect_refused,
    shared_averages::{AskedAverage, expect_average, rooms_at},
    source_answer,
};
use cefact_units::UnitCode;
use googletest::prelude::*;
use http::Method;
use ngsi_ld::model::{
    Input,
    Property,
    evolution::{AggregationMethod, TemporalEntity},
};

/// Pins: on a broker whose `federation.query.aggregation` is `instances`, over a Room it holds with temperature 27 and a
/// load in KGM and a source with temperature 21 and a load in GRM in the same hour, Retrieve and Query, by GET and by
/// POST, as `aggregatedValues` avg without a list answer 400 `BadRequestData` naming load, KGM and GRM, and a temperature
/// average of 24 without a warning under omit=load
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.5, 4.5.19
/// Recorded: the broker asks the sources for every instance of the window in one round and aggregates them beside its
/// own
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9034_an_entity_whose_parts_disagree_in_unit_code_refuses_the_aggregate_of_every_instance() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Edge)?;
    let source = ContextSource::start().await?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let part = |temperature: i64, unit: UnitCode, observed: &str| -> Result<TemporalEntity<Input>> {
        Ok(TemporalEntity::builder()
            .id(room_id.clone())
            .entity_type(room_type.clone())
            .property("temperature", Property::builder(temperature).observed_at(observed.parse()?))
            .property("load", Property::builder(5).unit_code(unit).observed_at(observed.parse()?))
            .build()?)
    };
    broker
        .temporal()
        .create_or_update(&part(27, UnitCode::Kgm, "2026-11-06T08:00:00Z")?)
        .send()
        .await?
        .created()?;
    let held = part(21, UnitCode::Grm, "2026-11-06T08:30:00Z")?;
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
    expect_refused(
        &broker,
        (&room_id, &room_type),
        &AskedAverage::default(),
        AggregationMethod::Avg,
        &["load", "KGM", "GRM"],
    )
    .await?;
    let omitting = AskedAverage::under(Lists::omitting("load")?);
    expect_average(&broker, (&room_id, &room_type), &omitting, "temperature", 24).await?;
    Ok(())
}
