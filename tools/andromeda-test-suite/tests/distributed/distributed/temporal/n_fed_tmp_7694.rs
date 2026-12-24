//! A split `scopeQ` answers each Scope event of the window once, whichever broker has it.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{Entity, EntityFragment, OneOrMany, Property, Scope, ScopeChange};

/// Pins: a Room is created in the Scope /a, replaced without a Scope and with a level at 09:00, and merged into the Scope
/// /b by the Core API of one broker, and the other has a temperature of it at 10:00. Query Temporal Evolution from 08:00
/// with `splitEntities` and scopeQ=/b answers the Room with three Scope events, the second a removal. It holds where broker
/// A has the Scope and where broker B does
/// Clause: 4.18, 4.5.6, 4.5.7, 5.7.4.4
/// Recorded: a Scope has no `instanceId`, so what several parts have of it is told to be one event by what it holds. The
/// removal is dated by its `deletedAt`. The level is what the broker of the Scope has of the Room in the window: a source
/// answers no Entity it has the Scope of alone
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7694_a_split_scope_query_answers_each_scope_event_once() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    for (scoped, measured) in [(&broker, &broker_b), (&broker_b, &broker)] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        let unscoped = || Entity::builder().id(room.id.clone()).entity_type(room.entity_type.clone());
        let in_a = unscoped().scope("/a").build()?;
        scoped.entities().create(&in_a).send().await?.done()?;
        let level = Property::builder(1).observed_at("2026-11-06T09:00:00Z".parse()?);
        scoped.entities().replace(&unscoped().property("level", level).build()?).send().await?.done()?;
        let to_b = EntityFragment::builder()
            .scope(ScopeChange::Set(OneOrMany::one("/b".parse::<Scope>()?)))
            .build()?;
        scoped.entities().merge(&room.id, &to_b).send().await?.done()?;
        room.hold(measured, &[Reading::new("temperature", 21, 10)]).await?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let asking = [
            ("type", room.entity_type.as_str()),
            ("timerel", "after"),
            ("timeAt", "2026-11-06T08:00:00Z"),
            ("scopeQ", "/b"),
            ("splitEntities", "true"),
            ("format", "temporalValues"),
        ];
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK));
        expect_that!(answer.body(), json_count("$", 1));
        expect_that!(answer.body(), json_count("$[0].scope.values", 3));
        for (position, value) in ["/a", "urn:ngsi-ld:null", "/b"].into_iter().enumerate() {
            expect_that!(answer.body(), json_equals(&format!("$[0].scope.values[{position}][0]"), value));
        }
    }
    Ok(())
}
