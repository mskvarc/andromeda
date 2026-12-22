//! The distinct count of a Room held in parts tells values apart by their datatype and language.

use andromeda_test_suite::{
    body_json::json_equals,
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

/// Pins: over a Room whose label the broker holds as the String x, as an x of a datatype of its own and as chat in French,
/// and broker B as that typed x, as x of the same `valueType`, as an `xsd:string` x and as chat in English, Retrieve and
/// Query as `aggregatedValues` answer distinctCount 4 and totalCount 7
/// Clause: Tables 4.5.19.1-1 and 4.5.19.1-2, 4.5.2, 5.7.3.4, 5.7.4.4, 4.5.5
/// Recorded: the tables count the distinct values and do not say when two values are one; Andromeda tells the values of a
/// Room held in parts apart as those of a Room it holds whole
#[gtest]
#[tokio::test]
async fn o_fed_tmp_7506_a_distinct_count_over_parts_tells_values_apart_by_datatype_and_language() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let here = [
        r#""value": "x""#,
        r#""value": {"@type": "https://example.com/Colour", "@value": "x"}"#,
        r#""value": {"@value": "chat", "@language": "fr"}"#,
    ];
    let there = [
        r#""value": {"@type": "https://example.com/Colour", "@value": "x"}"#,
        r#""value": "x", "valueType": "https://example.com/Colour""#,
        r#""value": {"@type": "http://www.w3.org/2001/XMLSchema#string", "@value": "x"}"#,
        r#""value": {"@value": "chat", "@language": "en"}"#,
    ];
    for (holder, hour, values) in [(&broker, "08", &here[..]), (&broker_b, "09", &there[..])] {
        let instances: Vec<String> = values
            .iter()
            .enumerate()
            .map(|(minute, value)| format!(r#"{{"type": "Property", {value}, "observedAt": "2026-11-06T{hour}:{minute:02}:00Z"}}"#))
            .collect();
        let evolution = format!(r#"{{"id": "{room_id}", "type": "{room_type}", "label": [{}]}}"#, instances.join(", "));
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
        ("aggrMethods", "distinctCount,totalCount"),
    ];
    let mut typed = vec![("type", room_type.as_str())];
    typed.extend(window);
    for (answer, label) in [
        (raw_temporal::retrieve(&broker, &room_id, &window).await?, "$.label"),
        (raw_temporal::query(&broker, &typed).await?, "$[0].label"),
    ] {
        expect_that!(answer.status(), eq(StatusCode::OK), "{label}");
        expect_that!(answer.body(), json_equals(&format!("{label}.distinctCount[0][0]"), 4), "{label}");
        expect_that!(answer.body(), json_equals(&format!("{label}.totalCount[0][0]"), 7), "{label}");
    }
    Ok(())
}
