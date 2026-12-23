//! A pick beside a datasetId answers no Entity it leaves without a member, whichever broker holds it.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::has_attribute,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, ResultsCount},
    },
    model::{Entity, EntityId, NgsiLdMediaType, Property},
    query::{EntitySplitting, projection::Projection},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over Rooms 1 and 2, which the broker holds, and Rooms 3 and 4, which broker B holds, the odd ones with a level in
/// the dataset a and the even ones with a level without a dataset, Query Entities with pick=level and the `datasetId` a
/// answers the two levels in the dataset a and counts 2, split or not, one to a page with a limit of 1, and under an
/// `EntityMap`. With pick=id,level it answers the four Rooms
/// Clause: 5.7.2.4, 5.7.2.5, 5.5.9.1, 5.5.14, 6.3.13, 4.21
/// Recorded: an Attribute without an instance in the named dataset "shall not be returned with the Entity", so a pick of
/// it alone leaves an object without a member, which is no Entity to answer or to count
#[gtest]
#[tokio::test]
async fn n_fed_qry_9864_a_pick_beside_a_dataset_answers_no_entity_it_leaves_empty() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let (room_type, dataset) = (namespace.entity_type("Room")?, namespace.dataset_id("Dataset", "a")?);
    let rooms = [
        namespace.urn("Room", 1)?,
        namespace.urn("Room", 2)?,
        namespace.urn("Room", 3)?,
        namespace.urn("Room", 4)?,
    ];
    let room = |id: &EntityId| Entity::builder().id(id.clone()).entity_type(room_type.clone());
    for (named, default, value, holder) in [(&rooms[0], &rooms[1], 0, &broker), (&rooms[2], &rooms[3], 2, &broker_b)] {
        let in_the_dataset = room(named).property("level", Property::builder(value).dataset_id(dataset.clone())).build()?;
        holder.entities().create(&in_the_dataset).send().await?.done()?;
        let without_one = room(default).property("level", 1).build()?;
        holder.entities().create(&without_one).send().await?.done()?;
    }
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);

    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let entities = reading.entities();
    let query = |pick: &str, splitting| -> Result<_> {
        Ok(entities
            .query_projected()
            .entity_type(&room_type)
            .pick(pick.parse::<Projection>()?)
            .dataset_ids(vec![dataset.clone()])
            .split_entities(splitting)
            .count(ResultsCount::Include))
    };
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let page = query("level", splitting)?.send().await?;
        expect_that!(
            page.items(),
            unordered_elements_are![has_attribute("level", property().value(0)), has_attribute("level", property().value(2))],
            "{splitting:?}"
        );
        expect_that!(page.total(), some(eq(2)), "{splitting:?}");
        for (offset, value) in [(0, Some(0)), (1, Some(2)), (2, None)] {
            let page = query("level", splitting)?.limit(1).offset(offset).send().await?;
            expect_that!(page.total(), some(eq(2)), "{splitting:?} at {offset}");
            match value {
                Some(value) => {
                    expect_that!(
                        page.items(),
                        elements_are![has_attribute("level", property().value(value))],
                        "{splitting:?} at {offset}"
                    );
                }
                None => {
                    expect_that!(page.items(), is_empty(), "{splitting:?} at {offset}");
                }
            }
        }
        let identified = query("id,level", splitting)?.send().await?;
        expect_that!(identified.total(), some(eq(4)), "{splitting:?}");
        for room in &rooms {
            expect_that!(identified.items(), contains(has_id(room)), "{splitting:?}");
        }
        let mapped = query("level", splitting)?.entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(mapped.items(), len(eq(2)), "{splitting:?}");
        expect_that!(mapped.total(), some(eq(2)), "{splitting:?}");
    }
    Ok(())
}
