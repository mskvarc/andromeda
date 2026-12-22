//! The aggregate of every instance the sources answered is reduced to the projection.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    projected_rooms::{Lists, hourly, members},
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Input,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: on a broker whose `federation.query.aggregation` is `instances`, Retrieve Temporal Evolution and Query Temporal
/// Evolution of Entities as `aggregatedValues` avg with pick=id,type,temperature of a Room it and a source each
/// hold with a temperature, 21 and 27, and a humidity in one hour answer `id`, `type` and one temperature average of 24,
/// and no humidity
/// Clause: 5.7.3.4, 5.7.3.5, 5.7.4.4, 5.7.4.5, 4.21, 4.5.19
/// Recorded: the broker asks the sources for every instance of the window in one round and aggregates them beside its
/// own
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9033_the_aggregate_of_every_instance_is_reduced_to_the_projection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Edge)?;
    let source = ContextSource::start().await?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let evolution = |minute: u32, temperature: i64| -> Result<TemporalEntity<Input>> {
        Ok(TemporalEntity::builder()
            .id(room_id.clone())
            .entity_type(room_type.clone())
            .property(
                "temperature",
                Property::builder(temperature).observed_at(format!("2026-11-06T08:{minute:02}:00Z").parse()?),
            )
            .property("humidity", Property::builder(40).observed_at(format!("2026-11-06T08:{minute:02}:00Z").parse()?))
            .build()?)
    };
    broker.temporal().create_or_update(&evolution(0, 21)?).send().await?.created()?;
    let held = evolution(30, 27)?;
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
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.endpoint("a")?)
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
    let reading = broker.with_accept(Accept::any());
    let pick = Lists::picking("id,type,temperature")?.pick;
    let retrieved = reading
        .temporal()
        .retrieve_projected_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Avg)?)
        .maybe_pick(pick.clone())
        .send()
        .await?;
    let page = reading
        .temporal()
        .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
        .entity_type(&room_type)
        .maybe_pick(pick)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    for reduced in [retrieved.body(), page.items().first().or_fail()?] {
        expect_that!(members(reduced), elements_are![eq(&"id"), eq(&"type"), eq(&"temperature")]);
        expect_that!(
            reduced,
            has_aggregate("temperature", AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(24))))
        );
    }
    Ok(())
}
