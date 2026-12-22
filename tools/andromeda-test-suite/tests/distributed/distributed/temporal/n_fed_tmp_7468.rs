//! The aggregates a source holds alone are reduced to the projection.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::{Lists, hourly, members},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: Retrieve Temporal Evolution and Query Temporal Evolution of Entities as `aggregatedValues` max of a Room only
/// broker B holds, with a level and a load broker A never recorded, answer `id`, `type` and level under
/// pick=id,type,level, only level under pick=level, every member but load under omit=load, and `id` and `type` alone
/// under pick=id,type
/// Clause: 5.7.3.4, 5.7.3.5, 5.7.4.4, 5.7.4.5, 4.21, 4.5.19
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7468_the_aggregates_a_source_holds_alone_are_reduced_to_the_projection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let level = namespace.attribute("level")?;
    let load = namespace.attribute("load")?;
    let evolution = TemporalEntity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property(level.clone(), Property::builder(21).observed_at("2026-11-06T08:00:00Z".parse()?))
        .property(load.clone(), Property::builder(40).observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    broker_b.temporal().create_or_update(&evolution).send().await?.created()?;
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
    let reading = broker.with_accept(Accept::any());
    for (lists, kept) in [
        (Lists::picking(&format!("id,type,{level}"))?, vec!["id", "type", level.as_ref()]),
        (Lists::picking(level.as_ref())?, vec![level.as_ref()]),
        (Lists::omitting(load.as_ref())?, vec!["id", "type", level.as_ref()]),
        (Lists::picking("id,type")?, vec!["id", "type"]),
    ] {
        let retrieved = reading
            .temporal()
            .retrieve_projected_aggregated(&room_id)
            .selection(hourly(AggregationMethod::Max)?)
            .maybe_pick(lists.pick.clone())
            .maybe_omit(lists.omit.clone())
            .send()
            .await?;
        let page = reading
            .temporal()
            .query_projected_aggregated(hourly(AggregationMethod::Max)?)
            .entity_type(&room_type)
            .maybe_pick(lists.pick.clone())
            .maybe_omit(lists.omit.clone())
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "under {lists:?}");
        for reduced in [retrieved.body(), page.items().first().or_fail()?] {
            expect_that!(members(reduced), eq(&kept), "under {lists:?}");
            if kept.contains(&level.as_ref()) {
                expect_that!(
                    reduced,
                    has_aggregate(level.as_ref(), AggregationMethod::Max, all!(len(eq(1)), nth(0, period().value(21)))),
                    "under {lists:?}"
                );
            }
        }
    }
    Ok(())
}
