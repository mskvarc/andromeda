//! A Snapshot of a filtered temporal query holds the history of an Entity past its first page.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    captured_rooms::capture,
    cleanup::Cleanup,
    filtered_history::{OTHERS, Others, evolution},
    namespace::Namespace,
    peer_role::PeerRole,
    raw_call::{call, target},
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::geometry::{Position, Shape},
    query::{geoquery, q, scope_query::ScopeQuery, temporal_query::TemporalQuery},
    snapshot::{QueryDocument, TemporalEvolutionQuery},
};

/// A temporal query for the Rooms of `room`'s type with one filter, beside the levels and the locations it leaves.
type Filtered = (QueryDocument<TemporalEvolutionQuery>, i64, i64);

/// The queries with `q=level>4`, `scopeQ=/a` and a geoquery near (9, 0).
fn filtered(room: &Room) -> Result<[Filtered; 3]> {
    let query =
        || -> Result<_> { Ok(QueryDocument::temporal_builder(TemporalQuery::after("2026-11-06T00:00:00Z".parse()?)).entities([room.entity_type.as_str()])) };
    let near = geoquery::near_max(1_000, Shape::Point(Position::try_new(9.0, 0.0)?));
    Ok([
        (query()?.q(q::attr("level").gt(4).build()?).build()?, 2, 2),
        (query()?.scope_q("/a".parse::<ScopeQuery>()?).build()?, 4, 2),
        (query()?.geo_q(near).build()?, 4, 1),
    ])
}

/// Requires a Snapshot at `broker` of each query for `room` to hold all of the `other`, and of the levels and the
/// locations as many as the filter leaves.
async fn expect_every_page(broker: &BrokerClient, namespace: &Namespace, room: &Room, holder: &str) -> Result<()> {
    for (query, levels, locations) in filtered(room)? {
        let asked = query.render();
        let id = capture(broker, namespace, [query]).await?;
        let counting = [
            ("type", room.entity_type.as_str()),
            ("format", "aggregatedValues"),
            ("aggrMethods", "totalCount"),
        ];
        let counted = call(
            broker,
            Method::GET,
            &target("temporal/entities", &[WINDOW.as_slice(), &counting].concat()),
            &[("Accept", "application/json"), ("NGSILD-Snapshot", id.to_string().as_str())],
            None,
        )
        .await?;
        expect_that!(counted.status(), eq(StatusCode::OK), "held {holder}, asked {asked:?}");
        for (attribute, count) in [("other", OTHERS), ("level", levels), ("location", locations)] {
            let periods = format!("$[0].{attribute}.totalCount");
            expect_that!(counted.body(), json_count(&periods, 1), "{attribute} held {holder}, asked {asked:?}");
            expect_that!(
                counted.body(),
                json_equals(&format!("{periods}[0][0]"), count),
                "{attribute} held {holder}, asked {asked:?}"
            );
        }
        broker.snapshots().delete(&id).send().await?;
    }
    Ok(())
}

/// Pins: a Room has 450 `other` from 09:00 on between the levels 9 at 08:00, 1 at 08:30, 8 at 11:00 and 2 at 21:00, the
/// Scope /a from 07:00 to 08:30, and the location (9, 0) at 08:00 and (50, 50) at 22:00. A Snapshot of a temporal query with
/// `q=level>4`, with `scopeQ=/a` or with a geoquery near (9, 0) holds the 450, the levels 9 and 8 with the `q` and all four
/// with the others, and the first location alone with the geoquery, whether broker A or broker B holds the Room
/// Clause: 5.7.4.4, 5.16.1.4, 6.3.10
/// Recorded: the Snapshot holds the result of the query, all pages of which "are to be retrieved completely", and the
/// clause selects an Entity by its instances in the interval of the query
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7626_a_snapshot_of_a_filtered_query_holds_every_page() -> Result<()> {
    let broker = broker::front()?;
    let here = Namespace::fresh();
    let room = Room::of(&here, 1)?;
    broker.temporal().create_or_update(&evolution(&room, Others::Held)?).send().await?;
    Box::pin(expect_every_page(&broker, &here, &room, "at broker A")).await?;

    let there = Namespace::fresh();
    let room = Room::of(&there, 1)?;
    broker::client(BrokerRole::B)?
        .temporal()
        .create_or_update(&evolution(&room, Others::Held)?)
        .send()
        .await?;
    broker
        .registrations()
        .register(&rooms_at(&there, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&there.registration_id(1)?);
    Box::pin(expect_every_page(&broker, &there, &room, "at broker B")).await
}
