//! An Entity whose listed Attribute is in another dataset than the named one is answered whichever broker holds it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::lacks_attribute,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
    raw_call::{call, target},
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Property},
    query::EntitySplitting,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value};

/// Pins: over Room 1, which the broker holds, and Room 2, which broker B holds, each with a level in the dataset b, and
/// Room 3 at broker B, which has a note and no level, Query Entities with attrs=level and the `datasetId` a answers Rooms 1
/// and 2 without a level, split or not, and counts 2. With a limit of 1 the pages hold one Room each and end there. In
/// the simplified representation and as `GeoJSON` it answers the same two
/// Clause: 5.7.2.4, 5.7.2.5, 4.5.5.1, 5.5.9, 6.3.13
/// Recorded: clause 5.7.2.4 asks of a matching Entity "at least one of the Attributes in the projection Attribute list",
/// and leaves an Attribute without an instance in the named dataset out of the Entity, which is answered
#[gtest]
#[tokio::test]
async fn n_fed_qry_9861_an_entity_of_another_dataset_is_answered_whichever_broker_holds_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_type = namespace.entity_type("Room")?;
    let (held, named) = (namespace.dataset_id("Dataset", "b")?, namespace.dataset_id("Dataset", "a")?);
    let rooms = [namespace.urn("Room", 1)?, namespace.urn("Room", 2)?, namespace.urn("Room", 3)?];
    for (id, holder) in [(&rooms[0], &broker), (&rooms[1], &broker_b)] {
        let room = Entity::builder()
            .id(id.clone())
            .entity_type(room_type.clone())
            .property("level", Property::builder(2).dataset_id(held.clone()))
            .build()?;
        holder.entities().create(&room).send().await?.done()?;
    }
    let without = Entity::builder()
        .id(rooms[2].clone())
        .entity_type(room_type.clone())
        .property("note", "blue")
        .build()?;
    broker_b.entities().create(&without).send().await?.done()?;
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

    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let page = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(&room_type)
            .attrs(vec!["level"])
            .dataset_ids(vec![named.clone()])
            .split_entities(splitting)
            .send()
            .await?;
        expect_that!(
            page.items(),
            unordered_elements_are![
                all!(has_id(&rooms[0]), lacks_attribute("level")),
                all!(has_id(&rooms[1]), lacks_attribute("level"))
            ],
            "{splitting:?}"
        );
    }

    let (kind, dataset) = (room_type.to_string(), named.to_string());
    let asking = [("type", kind.as_str()), ("attrs", "level"), ("datasetId", dataset.as_str()), ("count", "true")];
    for (representation, accept) in [
        (&[("limit", "1"), ("offset", "0")][..], "application/json"),
        (&[("limit", "1"), ("offset", "1")], "application/json"),
        (&[("limit", "1"), ("offset", "2")], "application/json"),
        (&[("format", "simplified")], "application/json"),
        (&[], "application/geo+json"),
    ] {
        let path = target("entities", &[&asking, representation].concat());
        let answer = call(&broker, Method::GET, &path, &[("Accept", accept)], None).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{representation:?} {accept}");
        let count = answer.headers().get("NGSILD-Results-Count").map(|count| count.to_str()).transpose()?;
        expect_that!(count, some(eq("2")), "{representation:?} {accept}");
        let body: Value = sonic_rs::from_slice(answer.body())?;
        let listed = body.get("features").unwrap_or(&body).as_array().or_fail()?;
        let expected = match representation {
            [("limit", _), ("offset", "2")] => 0,
            [("limit", _), ("offset", _)] => 1,
            _ => 2,
        };
        expect_that!(listed.len(), eq(expected), "{representation:?} {accept}");
        for room in listed {
            expect_that!(room.get("level"), none(), "{representation:?} {accept}");
        }
    }
    Ok(())
}
