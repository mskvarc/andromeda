//! A pick and an omit reduce a retrieved Entity whichever broker holds it.

use andromeda_test_suite::{
    body_json::{json_absent, json_exists},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
    raw_call::{call, target},
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::{
        Entity,
        GeoProperty,
        Relationship,
        geometry::{Position, Shape},
    },
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// What an answer holds under a projection, at paths of its body.
struct Projected {
    /// The parameters beside the projection.
    representation: &'static [(&'static str, &'static str)],
    /// The media type asked for.
    accept: &'static str,
    /// Where the retrieved Entity's Attributes are.
    attributes: &'static str,
}

/// Pins: over Room 1, which the broker holds, Room 2, which broker B holds, and Room 3, of which the broker holds the level
/// and the hall and broker B the note and the location, Retrieve Entity with pick=id,type,level answers the level and no
/// note, and with omit=level the note and no level, in the normalized, concise and simplified representations, with
/// sysAttrs, as `GeoJSON`, and with join=inline and join=flat. The Hall each Room names is reduced alike. With pick=missing
/// it answers 404
/// Clause: 5.7.1.5, 5.7.1.4, 4.21, 4.5.23.2, 4.5.23.3
/// Recorded: clause 5.7.1.5 reduces the target Entity, and "all Entities in the payload in the case of Linked Entity
/// retrieval", and neither depends on where an Entity is held
#[gtest]
#[tokio::test]
async fn n_fed_ret_9860_a_projection_reduces_an_entity_whichever_broker_holds_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let (room_type, hall_id) = (namespace.entity_type("Room")?, namespace.urn("Hall", 1)?);
    let hall = Entity::builder()
        .id(hall_id.clone())
        .entity_type(namespace.entity_type("Hall")?)
        .property("level", 0)
        .property("note", "ground floor")
        .build()?;
    broker.entities().create(&hall).send().await?.done()?;
    let rooms = [namespace.urn("Room", 1)?, namespace.urn("Room", 2)?, namespace.urn("Room", 3)?];
    let bare = |index: usize| Entity::builder().id(rooms[index].clone()).entity_type(room_type.clone());
    let place = || Position::try_new(4.5, 52.5).map(|position| GeoProperty::builder(Shape::Point(position)));
    for (index, holder) in [(0, &broker), (1, &broker_b)] {
        let room = bare(index)
            .property("level", 2)
            .property("note", "blue")
            .geo_property("location", place()?)
            .relationship("hall", Relationship::builder(hall_id.clone()))
            .build()?;
        holder.entities().create(&room).send().await?.done()?;
    }
    let here = bare(2)
        .property("level", 2)
        .relationship("hall", Relationship::builder(hall_id.clone()))
        .build()?;
    broker.entities().create(&here).send().await?.done()?;
    let there = bare(2).property("note", "blue").geo_property("location", place()?).build()?;
    broker_b.entities().create(&there).send().await?.done()?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);

    let json = |representation, attributes| Projected {
        representation,
        accept: "application/json",
        attributes,
    };
    let answers = [
        json(&[], "$"),
        json(&[("format", "concise")], "$"),
        json(&[("format", "simplified")], "$"),
        json(&[("options", "sysAttrs")], "$"),
        Projected {
            representation: &[],
            accept: "application/geo+json",
            attributes: "$.properties",
        },
        json(&[("join", "inline")], "$"),
        json(&[("join", "flat")], "$[*]"),
    ];
    for room in &rooms {
        let path = format!("entities/{room}");
        for Projected {
            representation,
            accept,
            attributes,
        } in &answers
        {
            for (projection, kept, left_out) in [(("pick", "id,type,level"), "level", "note"), (("omit", "level"), "note", "level")] {
                let asking = [&[projection], *representation].concat();
                let answer = call(&broker, Method::GET, &target(&path, &asking), &[("Accept", accept)], None).await?;
                expect_that!(answer.status(), eq(StatusCode::OK), "{room} {asking:?} {accept}");
                expect_that!(answer.body(), json_exists(&format!("{attributes}.{kept}")), "{room} {asking:?} {accept}");
                expect_that!(answer.body(), json_absent(&format!("{attributes}.{left_out}")), "{room} {asking:?} {accept}");
            }
        }
        let nested = target(&path, &[("join", "inline"), ("pick", "id,type,level,hall")]);
        let answer = call(&broker, Method::GET, &nested, &[("Accept", "application/json")], None).await?;
        expect_that!(answer.body(), json_exists("$.hall.entity.level"), "{room}");
        expect_that!(answer.body(), json_absent("$..note"), "{room}");
        let missing = target(&path, &[("pick", "missing")]);
        let answer = call(&broker, Method::GET, &missing, &[("Accept", "application/json")], None).await?;
        expect_that!(answer.status(), eq(StatusCode::NOT_FOUND), "{room}");
    }
    Ok(())
}
