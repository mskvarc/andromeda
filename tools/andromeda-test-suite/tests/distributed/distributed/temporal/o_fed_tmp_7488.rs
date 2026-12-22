//! An entity whose parts disagree in unit code refuses the aggregate over them.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::Lists,
    refused_aggregate::expect_refused,
    shared_averages::{AskedAverage, expect_average, rooms_at},
};
use cefact_units::UnitCode;
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        Input,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::EntitySplitting,
};

/// Pins: over a Room broker A holds with temperature 27 and a load in KGM and broker B with temperature 21 and a load in
/// GRM in the same hour, Retrieve and Query, by GET and by POST, as `aggregatedValues` avg answer 400 `BadRequestData`
/// naming load, KGM and GRM without a list, under attrs=load and with `splitEntities` true, and a temperature average of 24
/// without a warning under omit=load and under attrs=temperature
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.5, 4.5.19
/// Recorded: clauses 5.7.3.4 and 5.7.4.4 aggregate the Entity merged from every part and clause 4.5.19 says nothing about
/// instances whose `unitCode` differs; Andromeda refuses the merged Entity as it refuses one held whole
#[gtest]
#[tokio::test]
async fn o_fed_tmp_7488_an_entity_whose_parts_disagree_in_unit_code_refuses_the_aggregate_over_them() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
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
    broker_b
        .temporal()
        .create_or_update(&part(21, UnitCode::Grm, "2026-11-06T08:30:00Z")?)
        .send()
        .await?
        .created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let split = AskedAverage {
        splitting: Some(EntitySplitting::Split),
        ..AskedAverage::default()
    };
    for asked in [AskedAverage::default(), AskedAverage::naming(vec!["load".parse()?]), split] {
        expect_refused(&broker, (&room_id, &room_type), &asked, AggregationMethod::Avg, &["load", "KGM", "GRM"]).await?;
    }
    for asked in [
        AskedAverage::under(Lists::omitting("load")?),
        AskedAverage::naming(vec!["temperature".parse()?]),
    ] {
        expect_average(&broker, (&room_id, &room_type), &asked, "temperature", 24).await?;
    }
    Ok(())
}
