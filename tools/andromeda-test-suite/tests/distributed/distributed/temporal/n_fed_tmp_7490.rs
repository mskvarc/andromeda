//! Unit codes that disagree past the lastN of the merged entity refuse nothing.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    peer_role::PeerRole,
    problem::problem,
    projected_rooms::hourly,
    shared_averages::rooms_at,
};
use cefact_units::UnitCode;
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        ErrorType,
        Input,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
};

/// Pins: over a Room broker A holds with a load of 5 KGM at 08:00 and 7 GRM at 08:10 and broker B with one of 10 KGM at
/// 08:40 and 20 KGM at 08:50, Retrieve and Query as `aggregatedValues` avg with `lastN` 2 answer the average 15 without a
/// warning, and with `lastN` 3, which reaches the 7 GRM, 400 `BadRequestData` naming load
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7490_unit_codes_disagreeing_past_the_last_n_of_the_merged_entity_refuse_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let part = |loads: [(i64, UnitCode, u32); 2]| -> Result<TemporalEntity<Input>> {
        let mut room = TemporalEntity::builder().id(room_id.clone()).entity_type(room_type.clone());
        for (load, unit, minute) in loads {
            let observed = format!("2026-11-06T08:{minute:02}:00Z");
            room = room.property("load", Property::builder(load).unit_code(unit).observed_at(observed.parse()?));
        }
        Ok(room.build()?)
    };
    let older = part([(5, UnitCode::Kgm, 0), (7, UnitCode::Grm, 10)])?;
    broker.temporal().create_or_update(&older).send().await?.created()?;
    let newer = part([(10, UnitCode::Kgm, 40), (20, UnitCode::Kgm, 50)])?;
    broker_b.temporal().create_or_update(&newer).send().await?.created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let heads = broker.with_heads().with_accept(Accept::any());
    let averaged = || has_aggregate("load", AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(15))));
    let retrieved = heads
        .temporal()
        .retrieve_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Avg)?.last_n(2))
        .send()
        .await?;
    expect_that!(retrieved.outcome.body(), averaged());
    expect_that!(retrieved.head.headers().get("ngsild-warning"), none());
    let queried = heads
        .temporal()
        .query_aggregated(hourly(AggregationMethod::Avg)?.last_n(2))
        .entity_type(&room_type)
        .send()
        .await?;
    expect_that!(queried.outcome.items(), len(eq(1)));
    expect_that!(queried.outcome.items().first().or_fail()?, averaged());
    expect_that!(queried.head.headers().get("ngsild-warning"), none());
    let refusing = broker.with_responses().with_accept(Accept::any());
    let refusal = || problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("load");
    let retrieved = refusing
        .temporal()
        .retrieve_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Avg)?.last_n(3))
        .send()
        .await;
    expect_that!(&retrieved, refusal());
    let queried = refusing
        .temporal()
        .query_aggregated(hourly(AggregationMethod::Avg)?.last_n(3))
        .entity_type(&room_type)
        .send()
        .await;
    expect_that!(&queried, refusal());
    Ok(())
}
