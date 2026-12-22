//! A requested String only a source holds refuses an average.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::{Lists, hourly},
    refused_aggregate::expect_ineligible,
    shared_averages::{AskedAverage, expect_average, rooms_at},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::EntitySplitting,
};

/// Pins: over a Room only broker B holds, with a temperature of 21 and the String name Lab, Retrieve and Query by GET and
/// by POST as `aggregatedValues` avg answer 400 `InvalidRequest` naming name and avg under attrs=name, split or not, under
/// pick=id,type,name and under both names in attrs, while attrs=temperature answers the average 21, omit=temperature an
/// empty avg for the name, and max under pick=id,type,name the value Lab
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19.1
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7496_a_requested_string_only_a_source_holds_refuses_an_average() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let held = TemporalEntity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("name", Property::builder("Lab").observed_at("2026-11-06T08:00:00Z".parse()?))
        .property("temperature", Property::builder(21).observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    broker_b.temporal().create_or_update(&held).send().await?.created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let naming = |names: &[&str]| -> Result<AskedAverage> { Ok(AskedAverage::naming(names.iter().map(|name| name.parse()).collect::<Result<_, _>>()?)) };
    for asked in [
        naming(&["name"])?,
        naming(&["temperature", "name"])?,
        AskedAverage {
            splitting: Some(EntitySplitting::Split),
            ..naming(&["name"])?
        },
        AskedAverage::under(Lists::picking("id,type,name")?),
    ] {
        expect_ineligible(&broker, (&room_id, &room_type), &asked, AggregationMethod::Avg, "name").await?;
    }
    expect_average(&broker, (&room_id, &room_type), &naming(&["temperature"])?, "temperature", 21).await?;
    let reading = broker.with_accept(Accept::any());
    let unnamed = reading
        .temporal()
        .retrieve_projected_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Avg)?)
        .maybe_omit(Lists::omitting("temperature")?.omit)
        .send()
        .await?;
    expect_that!(unnamed.body(), has_aggregate("name", AggregationMethod::Avg, len(eq(0))));
    let ordered = reading
        .temporal()
        .retrieve_projected_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Max)?)
        .maybe_pick(Lists::picking("id,type,name")?.pick)
        .send()
        .await?;
    expect_that!(
        ordered.body(),
        has_aggregate("name", AggregationMethod::Max, all!(len(eq(1)), nth(0, period().value("Lab"))))
    );
    Ok(())
}
