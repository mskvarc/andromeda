//! A languageMap held in parts is a JSON Object to the aggregate of the parts.

use andromeda_test_suite::{
    body_json::{json_contains_text, json_count, json_equals},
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

/// Pins: over a Room whose title the broker holds as a `LanguageProperty` of one language and broker B as one of two,
/// Retrieve and Query as `aggregatedValues` avg and totalCount answer 400 `InvalidRequest` under attrs=title, and
/// without a list no period for avg and the totalCount 2
/// Clause: Table 4.5.19.1-1, 4.5.18.2, 5.7.3.4, 5.7.4.4, 4.5.5
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7505_a_language_map_held_in_parts_has_no_average() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    for (holder, map, minute) in [
        (&broker, r#"{"en": "Laboratory"}"#, "00"),
        (&broker_b, r#"{"en": "Laboratory", "nl": "Laboratorium"}"#, "30"),
    ] {
        let evolution = format!(
            r#"{{"id": "{room_id}", "type": "{room_type}",
                "title": [{{"type": "LanguageProperty", "languageMap": {map}, "observedAt": "2026-11-06T08:{minute}:00Z"}}]}}"#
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
    let window = [
        ("timerel", "after"),
        ("timeAt", "2026-11-06T00:00:00Z"),
        ("format", "aggregatedValues"),
        ("aggrMethods", "avg,totalCount"),
    ];
    let mut naming = window.to_vec();
    naming.push(("attrs", "title"));
    let mut typed = window.to_vec();
    typed.push(("type", room_type.as_str()));
    let mut typed_naming = naming.clone();
    typed_naming.push(("type", room_type.as_str()));
    for refused in [
        raw_temporal::retrieve(&broker, &room_id, &naming).await?,
        raw_temporal::query(&broker, &typed_naming).await?,
    ] {
        expect_that!(refused.status(), eq(StatusCode::BAD_REQUEST));
        expect_that!(refused.body(), json_contains_text("$.type", "InvalidRequest"));
    }
    for (answer, title) in [
        (raw_temporal::retrieve(&broker, &room_id, &window).await?, "$.title"),
        (raw_temporal::query(&broker, &typed).await?, "$[0].title"),
    ] {
        expect_that!(answer.status(), eq(StatusCode::OK), "{title}");
        expect_that!(answer.body(), json_count(&format!("{title}.avg"), 0), "{title}");
        expect_that!(answer.body(), json_equals(&format!("{title}.totalCount[0][0]"), 2), "{title}");
    }
    Ok(())
}
