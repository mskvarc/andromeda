//! A Scope removal a client dated ends the Scope at that instant, whichever broker holds the history.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;
use sonic_rs::json;

/// Pins: a Room is in the Scope /a from 07:00 on and out of it from 09:00 on, written with an `observedAt` each. The
/// front broker and broker B each hold one. Retrieve Temporal Evolution at the front answers the removal of either with
/// its `observedAt` beside its `deletedAt`, and a split Query with scopeQ=/a selects both in a window from 08:00 on and
/// neither in one from 10:00 on
/// Clause: 4.5.6, 4.18, 5.7.4.4
/// Recorded: clause 4.5.6 gives an instance of the Scope an `observedAt`. The removal is recorded when it is written, so
/// its `deletedAt` doesn't say when the Scope ended
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7570_a_dated_scope_removal_ends_the_scope_at_its_instant_at_any_holder() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_type = namespace.entity_type("Room")?;
    let rooms = [namespace.urn("Room", 1)?, namespace.urn("Room", 2)?];
    for (room, holder) in rooms.iter().zip([broker::front()?, broker::client(BrokerRole::B)?]) {
        let evolution = json!({
            "id": room.to_string(),
            "type": room_type.as_str(),
            "scope": [
                {"type": "Property", "value": "/a", "observedAt": "2026-11-06T07:00:00Z"},
                {"type": "Property", "value": "urn:ngsi-ld:null", "observedAt": "2026-11-06T09:00:00Z"}
            ],
            "temperature": [
                {"type": "Property", "value": 20, "observedAt": "2026-11-06T08:30:00Z"},
                {"type": "Property", "value": 21, "observedAt": "2026-11-06T11:00:00Z"}
            ]
        });
        let created = raw_temporal::create(&holder, &evolution.to_string()).await?;
        verify_that!(created.status(), eq(StatusCode::CREATED))?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for room in &rooms {
        let answer = raw_temporal::retrieve(&broker, room, &[("options", "sysAttrs")]).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{room}");
        expect_that!(answer.body(), json_equals("$.scope[1].value", "urn:ngsi-ld:null"), "{room}");
        expect_that!(answer.body(), json_equals("$.scope[1].observedAt", "2026-11-06T09:00:00Z"), "{room}");
        expect_that!(answer.body(), not(json_absent("$.scope[1].deletedAt")), "{room}");
    }
    for (from, selected) in [("2026-11-06T08:00:00Z", 2), ("2026-11-06T10:00:00Z", 0)] {
        let asking = [
            ("type", room_type.as_str()),
            ("timerel", "after"),
            ("timeAt", from),
            ("scopeQ", "/a"),
            ("splitEntities", "true"),
        ];
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{from}");
        expect_that!(answer.body(), json_count("$", selected), "{from}");
    }
    Ok(())
}
