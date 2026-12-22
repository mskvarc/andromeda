//! The instances a source answers are reduced to the projection.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::{Lists, room},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    query::temporal_query,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: Retrieve Temporal Evolution and Query Temporal Evolution of Entities, normalized, of a Room only broker B holds
/// with temperature, humidity and name answer the Room with only `id`, `type` and temperature under
/// pick=id,type,temperature, and without humidity and name under omit=humidity,name
/// Clause: 5.7.3.4, 5.7.3.5, 5.7.4.4, 5.7.4.5, 4.21
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7472_the_instances_a_source_answers_are_reduced_to_the_projection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let evolution = room(&room_id, &room_type, 21, 40)?;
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
    let window = || -> Result<_> { Ok(temporal_query::after("2026-11-06T00:00:00Z".parse()?)) };
    for lists in [Lists::picking("id,type,temperature")?, Lists::omitting("humidity,name")?] {
        let retrieved = reading
            .temporal()
            .retrieve_projected(&room_id)
            .selection(window()?)
            .maybe_pick(lists.pick.clone())
            .maybe_omit(lists.omit.clone())
            .send()
            .await?;
        let page = reading
            .temporal()
            .query_projected(window()?)
            .entity_type(&room_type)
            .maybe_pick(lists.pick.clone())
            .maybe_omit(lists.omit.clone())
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "under {lists:?}");
        for reduced in [retrieved.body(), page.items().first().or_fail()?] {
            expect_that!(reduced.id.as_ref(), some(eq(&room_id)), "under {lists:?}");
            let names: Vec<&str> = reduced.attributes.iter().map(|(name, _)| name.as_ref()).collect();
            expect_that!(names, elements_are![eq(&"temperature")], "under {lists:?}");
        }
    }
    Ok(())
}
