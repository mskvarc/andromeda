//! A page that names one Entity of an `EntityMap` keeps the others a source holds.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, ResultsCount},
    },
    model::{Entity, EntityFragment, EntityId, NgsiLdMediaType},
    query::{EntitySplitting, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over Vehicle 1 at the front broker and Vehicles 2 to 4 at broker B, Query Entities with q speed>50 naming an
/// `EntityMap` of the four and the id of Vehicle 2 answers that Vehicle, and the same query naming the map and no id then
/// answers and counts all four, with `splitEntities` false and true. Vehicle 3, whose speed has dropped to 10 in between,
/// is answered no more and leaves the map
/// Clause: 5.5.14, 4.3.6.7, 5.5.9.3, 5.7.2.4, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_pag_9894_a_page_naming_one_entity_keeps_the_others_of_the_map() -> Result<()> {
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let namespace = Namespace::fresh();
        let vehicle_type = namespace.entity_type("Vehicle")?;
        let ids = (1..=4_u8).map(|n| Ok(namespace.urn("Vehicle", n)?)).collect::<Result<Vec<EntityId>>>()?;
        let vehicles = ids
            .iter()
            .map(|id| {
                Ok(Entity::builder()
                    .id(id.clone())
                    .entity_type(vehicle_type.clone())
                    .property("speed", 60)
                    .build()?)
            })
            .collect::<Result<Vec<_>>>()?;
        let (here, at_b) = vehicles.split_first().or_fail()?;
        broker.entities().create(here).send().await?.done()?;
        broker_b.entities().batch_create(at_b).send().await?.done()?;
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // The registration is deleted when the round ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);

        let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
        let entities = reading.entities();
        let query = || {
            entities
                .query()
                .entity_type(&vehicle_type)
                .q(q::attr("speed").gt(50))
                .split_entities(splitting)
                .count(ResultsCount::Include)
        };
        let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(created.total(), some(eq(4)), "{splitting:?}");
        let map = created.entity_map().valid().or_fail()?;
        let reused = EntityMapRequest::reuse(map.clone());
        let named = || query().ids(vec![ids[1].clone()]).entity_map(&reused);

        let page = named().send().await?;
        let answered: Vec<_> = page.items().iter().map(|vehicle| &vehicle.id).collect();
        expect_that!(answered, container_eq([&ids[1]]), "{splitting:?}");
        let page = query().entity_map(&reused).send().await?;
        let answered: Vec<_> = page.items().iter().map(|vehicle| vehicle.id.clone()).collect();
        expect_that!(answered, container_eq(ids.clone()), "{splitting:?}");
        expect_that!(page.total(), some(eq(4)), "{splitting:?}");

        let slowed = EntityFragment::builder().property("speed", 10).build()?;
        broker_b.entities().update_attributes(&ids[2], &slowed).send().await?.done()?;
        named().send().await?;
        let map_id = map.id().or_fail()?;
        let listed = reading.entity_maps().retrieve(&map_id).send().await?;
        expect_that!(listed.entity_map.contains_key(&ids[2]), eq(true), "{splitting:?}, not asked about yet");
        let page = query().entity_map(&reused).send().await?;
        expect_that!(page.total(), some(eq(3)), "{splitting:?}");
        let listed = reading.entity_maps().retrieve(&map_id).send().await?;
        let kept: Vec<bool> = ids.iter().map(|id| listed.entity_map.contains_key(id)).collect();
        expect_that!(kept, elements_are![eq(&true), eq(&true), eq(&false), eq(&true)], "{splitting:?}");
    }
    Ok(())
}
