//! A languageMap held in parts is one distinct value whatever the order of its languages.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: over a Room whose title the broker holds as the languageMap en Laboratory, nl Laboratorium and broker B as the
/// same map with nl first, Retrieve and Query as `aggregatedValues` answer the `distinctCount` 1 and the `totalCount` 2
/// Clause: Table 4.5.19.1-1, 4.5.18.2, 5.7.3.4, 5.7.4.4
/// Recorded: a languageMap is a JSON Object, an unordered collection of members (IETF RFC 8259 section 1)
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7508_a_language_map_held_in_parts_is_one_value_in_any_order() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    for (holder, map, hour) in [
        (&broker, r#"{"en": "Laboratory", "nl": "Laboratorium"}"#, "08"),
        (&broker_b, r#"{"nl": "Laboratorium", "en": "Laboratory"}"#, "09"),
    ] {
        let evolution = format!(
            r#"{{"id": "{}", "type": "{}",
                "title": [{{"type": "LanguageProperty", "languageMap": {map}, "observedAt": "2026-11-06T{hour}:00:00Z"}}]}}"#,
            room.id, room.entity_type
        );
        let created = raw_temporal::create(holder, &evolution).await?;
        expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let mut counting = WINDOW.to_vec();
    counting.extend([("format", "aggregatedValues"), ("aggrMethods", "distinctCount,totalCount")]);
    for (answer, answered) in room.read(&broker, &counting).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}");
        expect_that!(answer.body(), json_equals(&format!("{answered}.title.distinctCount[0][0]"), 1), "{answered}");
        expect_that!(answer.body(), json_equals(&format!("{answered}.title.totalCount[0][0]"), 2), "{answered}");
    }
    Ok(())
}
