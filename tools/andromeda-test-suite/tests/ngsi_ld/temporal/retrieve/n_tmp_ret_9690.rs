//! A read that keeps the Scope alone answers the one in force in the window.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
    broker,
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
    scoped_rooms::{ScopeEvent::Set, hold_scoped, scope_pairs},
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: Room 1 has the Scope /a from 06:00 and a temperature at 09:00, and Room 2 the Scope /a from 06:00 and a temperature
/// at 05:00. From 08:00, Retrieve Temporal Evolution under `pick=scope`, and under an `omit` of every other member, answers
/// Room 1 with the Scope and nothing else, and 404 for Room 2. Query Temporal Evolution under them answers Room 1 so, and
/// counts one
/// Clause: 5.7.3.4, 5.7.3.5, 5.7.4.4, 5.7.4.5, 4.18, 4.21
/// Recorded: an Entity is found by its data in the window, and "every Entity within the payload body is reduced down to only
/// contain the defined Entity members" afterwards
#[gtest]
#[tokio::test]
async fn n_tmp_ret_9690_a_read_that_keeps_the_scope_alone_answers_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
    for (room, hour) in rooms.iter().zip([9, 5]) {
        hold_scoped(room, &broker, &[Set("/a", 6)], &[hour]).await?;
    }
    let window = [("timerel", "after"), ("timeAt", "2026-11-06T08:00:00Z"), ("format", "temporalValues")];
    for scope_alone in [("pick", "scope"), ("omit", "id,type,temperature")] {
        let asking = [&window[..], &[scope_alone]].concat();
        let retrieved = raw_temporal::retrieve(&broker, &rooms[0].id, &asking).await?;
        expect_that!(retrieved.status(), eq(StatusCode::OK), "{scope_alone:?}");
        expect_that!(retrieved.body(), json_equals("$.scope.values", scope_pairs(&[Set("/a", 6)])), "{scope_alone:?}");
        for member in ["$.id", "$.type", "$.temperature"] {
            expect_that!(retrieved.body(), json_absent(member), "{scope_alone:?}");
        }
        let without_data = raw_temporal::retrieve(&broker, &rooms[1].id, &asking).await?;
        expect_that!(without_data.status(), eq(StatusCode::NOT_FOUND), "{scope_alone:?}");
        let querying = [&asking[..], &[("type", rooms[0].entity_type.as_str()), ("count", "true")]].concat();
        let queried = raw_temporal::query(&broker, &querying).await?;
        expect_that!(queried.status(), eq(StatusCode::OK), "{scope_alone:?}");
        expect_that!(queried.body(), json_count("$", 1), "{scope_alone:?}");
        expect_that!(
            queried.body(),
            json_equals("$[0].scope.values", scope_pairs(&[Set("/a", 6)])),
            "{scope_alone:?}"
        );
        let count = queried.headers().get("NGSILD-Results-Count").and_then(|count| count.to_str().ok());
        expect_that!(count, some(eq("1")), "{scope_alone:?}");
    }
    Ok(())
}
