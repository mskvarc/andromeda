//! A split query answers the Scope of a source's Room only when its attrs names it.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_exists},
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

/// Pins: over a Room broker B alone holds with a temperature, a humidity and a scope, Query Temporal Evolution of Entities
/// with `splitEntities` true answers temperature without scope and humidity under attrs=temperature, and temperature
/// beside scope without humidity under attrs=temperature,scope
/// Clause: 5.7.4.4, 4.18, Table 6.18.3.2-1
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7504_a_split_query_answers_the_scope_only_when_its_attrs_names_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let evolution = format!(
        r#"{{"id": "{room_id}", "type": "{room_type}",
            "scope": [{{"type": "Property", "value": "/Madrid", "observedAt": "2026-11-06T08:00:00Z"}}],
            "temperature": [{{"type": "Property", "value": 21, "observedAt": "2026-11-06T08:00:00Z"}}],
            "humidity": [{{"type": "Property", "value": 40, "observedAt": "2026-11-06T08:00:00Z"}}]}}"#
    );
    let created = raw_temporal::create(&broker_b, &evolution).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for (attrs, scope) in [("temperature", json_absent("$[0].scope")), ("temperature,scope", json_exists("$[0].scope"))] {
        let answer = raw_temporal::query(
            &broker,
            &[
                ("type", room_type.as_str()),
                ("attrs", attrs),
                ("timerel", "after"),
                ("timeAt", "2026-11-06T00:00:00Z"),
                ("splitEntities", "true"),
            ],
        )
        .await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "under attrs={attrs}");
        expect_that!(answer.body(), json_count("$", 1), "under attrs={attrs}");
        expect_that!(answer.body(), json_exists("$[0].temperature"), "under attrs={attrs}");
        expect_that!(answer.body(), json_absent("$[0].humidity"), "under attrs={attrs}");
        expect_that!(answer.body(), scope, "under attrs={attrs}");
    }
    Ok(())
}
