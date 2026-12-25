//! The pages of an `EntityMap` over split Entities answer every Entity the query matches, each once.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, ResultsCount},
    },
    model::{Entity, EntityId, NgsiLdMediaType, Output, Relationship, VocabTerm},
    query::{
        EntitySplitting,
        Join,
        q::{self, builders::QueryBuilder},
    },
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// A query over the seven Entities of one kind, and those it answers.
struct Selection {
    /// The kind.
    kind: &'static str,
    /// The filter.
    q: Option<QueryBuilder>,
    /// The join a filter over a Relationship needs.
    join: Option<Join>,
    /// The numbers of the Entities answered.
    answered: &'static [u8],
}

/// Buses, which no source answers, Vans, of which one answers a part of two, and Cars, which none answers while some of
/// their Garages are at one.
fn selections() -> [Selection; 5] {
    let all = &[1, 2, 3, 4, 5, 6, 7];
    let selection = |kind, q, answered| Selection { kind, q, join: None, answered };
    [
        selection("Bus", None, all),
        selection("Bus", Some(q::attr("level").gt(2)), &[3, 4, 5, 6, 7]),
        selection("Van", None, all),
        selection("Van", Some(q::attr("level").gt(3).or(q::attr("fuel").gt(50))), &[2, 4, 5, 6, 7]),
        Selection {
            join: Some(Join::Inline),
            ..selection("Car", Some(q::attr("park").linked("height").gt(5)), &[1, 2, 3, 5, 6, 7])
        },
    ]
}

/// Creates seven Buses, Vans and Cars at the front broker, each with its number as `level`, and registers broker B for all
/// of them and for the Garages. Broker B has a `fuel` of Vans 2 and 5 alone. Each Car is parked in the Garage of its
/// number: Garage 2 has its `height` at broker B alone, Garage 3 at the front broker, Garage 4 has none, and the others
/// have a `width` at the front broker and the `height` at broker B. The registration is deleted with what is returned.
async fn place(namespace: &Namespace) -> Result<Cleanup> {
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let entity = |kind: &str, n: u8| -> Result<_> { Ok(Entity::builder().id(namespace.urn(kind, n)?).entity_type(namespace.entity_type(kind)?)) };
    let garage_type = VocabTerm::from(&namespace.entity_type("Garage")?);
    let mut here = vec![entity("Garage", 3)?.property("height", 9).build()?];
    for n in 1..=7 {
        let garage = Relationship::builder(namespace.urn("Garage", n)?).object_type(garage_type.clone());
        for kind in ["Bus", "Van"] {
            here.push(entity(kind, n)?.property("level", i64::from(n)).build()?);
        }
        here.push(entity("Car", n)?.relationship("park", garage).build()?);
    }
    for n in [1, 4, 5, 6, 7] {
        here.push(entity("Garage", n)?.property("width", 2).build()?);
    }
    let mut at_b = Vec::new();
    for n in [2, 5] {
        at_b.push(entity("Van", n)?.property("fuel", 60).build()?);
    }
    for n in [1, 2, 5, 6, 7] {
        at_b.push(entity("Garage", n)?.property("height", 9).build()?);
    }
    let registered = |kind: &str| -> Result<RegistrationInfo> {
        let entities = EntityInfo::new(namespace.entity_type(kind)?).with_id_pattern(namespace.id_pattern(kind)?);
        Ok(RegistrationInfo::builder().entities([entities]).build()?)
    };
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([registered("Bus")?, registered("Van")?, registered("Car")?, registered("Garage")?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // The registration is deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let cleanup = Cleanup::of(&broker).registration(&registration_id);
    broker.entities().batch_create(&here).send().await?.done()?;
    broker_b.entities().batch_create(&at_b).send().await?.done()?;
    Ok(cleanup)
}

/// The identifiers of `entities`, in the order of the page.
fn ids(entities: &[Entity<Output>]) -> Vec<EntityId> {
    entities.iter().map(|entity| entity.id.clone()).collect()
}

/// Pins: Query Entities with `splitEntities` true, limit 2 and `entityMap` true, and then the pages under the map,
/// answer each Entity the query matches once and give their number as the count of every page, where the registered
/// source answers no queried Entity and where it answers a part of two, with no q, with a q, and with a q that follows a
/// Relationship to Entities the source holds or holds a part of. A page naming one id in between answers that Entity and
/// costs the map none of the others. The `EntityMap` ends up listing the Entities answered and none of those whose parts
/// together don't match
/// Clause: 5.5.9.3, 5.5.14, 4.3.6.7, 5.7.2.4, 6.3.13
#[gtest]
#[tokio::test]
async fn n_qry_pag_9893_the_pages_of_a_map_over_split_entities_answer_each_entity_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let _registration = place(&namespace).await?;
    let reading = broker::front()?.with_accept(Accept::new(NgsiLdMediaType::Json));
    let entities = reading.entities();
    for Selection { kind, q, join, answered } in selections() {
        let entity_type = namespace.entity_type(kind)?;
        let expected = answered.iter().map(|n| Ok(namespace.urn(kind, n)?)).collect::<Result<Vec<_>>>()?;
        let count = u32::try_from(expected.len())?;
        let case = format!("{kind}, q {}", q.is_some());
        let query = || {
            entities
                .query()
                .entity_type(&entity_type)
                .maybe_q(q.clone())
                .maybe_join(join)
                .split_entities(EntitySplitting::Split)
                .count(ResultsCount::Include)
                .limit(2)
        };
        let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(created.total(), some(eq(u64::from(count))), "{case}");
        let map = created.entity_map().valid().or_fail()?;
        let reused = EntityMapRequest::reuse(map.clone());
        for n in [5, 7] {
            let named = namespace.urn(kind, n)?;
            let page = query().ids(vec![named.clone()]).entity_map(&reused).send().await?;
            expect_that!(ids(page.items()), container_eq([named]), "{case}, naming {n}");
        }
        let mut paged = ids(created.items());
        for offset in (2..count).step_by(2) {
            let page = query().offset(offset).entity_map(&reused).send().await?;
            expect_that!(page.total(), some(eq(u64::from(count))), "{case}, from {offset}");
            paged.extend(ids(page.items()));
        }
        expect_that!(paged, container_eq(expected), "{case}");

        let listed = reading.entity_maps().retrieve(&map.id().or_fail()?).send().await?;
        for n in 1..=7 {
            let is_listed = listed.entity_map.contains_key(&namespace.urn(kind, n)?);
            expect_that!(is_listed, eq(answered.contains(&n)), "{case}, the entry of {n}");
        }
    }
    Ok(())
}
