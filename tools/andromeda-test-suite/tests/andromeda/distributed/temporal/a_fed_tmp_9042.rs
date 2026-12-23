//! A request under an Entity Map groups by the keys the first one met.

use andromeda_test_suite::{
    body_json::{json_equals, json_includes},
    broker,
    cleanup::Cleanup,
    namespace::Namespace,
    raw_call::{call, target},
    room_readings::Room,
    shared_averages::rooms_at,
    zoned_rooms::{NORTH, SPEEDS, answer_zone, hold, source},
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// Pins: over a Room whose speeds 10, 20 and 30 the broker and whose zone, north from 08:00, a source holds, Retrieve and
/// Query as `groupedValues` avg by zone with attrs=speed and `entityMap` true answer 201 and an `EntityMap` listing the
/// registration of the source for the Room, and the same request under that map answers the same averages: 10 under
/// `@none` and 25 under north over the whole window, and 25 under north alone from 08:30 on, before which the Room entered
/// the north
/// Clause: 5.5.14, 5.2.39, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The map fixes the sources a request
/// under it reaches, and the one that holds the key gave no speed
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9042_an_entity_map_lists_the_source_of_a_key() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    hold(&broker, &room, SPEEDS).await?;
    let source = source().await?;
    answer_zone(&source, &room, ("after", "2026-11-06T00:00:00Z"), NORTH).await?;
    answer_zone(&source, &room, ("before", "2026-11-06T08:30:00Z"), NORTH).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let registration_id = namespace.registration_id(1)?.to_string();
    let whole: &[(&str, i64)] = &[("@none", 10), ("north", 25)];
    for (opening, zones) in [("2026-11-06T00:00:00Z", whole), ("2026-11-06T08:30:00Z", &[("north", 25)])] {
        for (path, answered) in [(format!("temporal/entities/{}", room.id), "$"), ("temporal/entities".to_owned(), "$[0]")] {
            let mut asking = vec![
                ("timerel", "after"),
                ("timeAt", opening),
                ("attrs", "speed"),
                ("format", "groupedValues"),
                ("aggrMethods", "avg"),
                ("aggrGroupBy", "zone"),
            ];
            if answered == "$[0]" {
                asking.push(("type", room.entity_type.as_str()));
            }
            let json = ("Accept", "application/json");
            let mapped = target(&path, &[asking.as_slice(), &[("entityMap", "true")]].concat());
            let first = call(&broker, Method::GET, &mapped, &[json], None).await?;
            expect_that!(first.status(), eq(StatusCode::CREATED), "{path} from {opening}");
            let map = first.headers().get("ngsild-entitymap").or_fail()?.to_str()?.to_owned();
            let recorded = call(&broker, Method::GET, &format!("entityMaps/{map}"), &[json], None).await?;
            expect_that!(
                recorded.body(),
                json_includes(&format!("$.entityMap['{}']", room.id), registration_id.as_str()),
                "{path} from {opening}"
            );
            let following = call(&broker, Method::GET, &target(&path, &asking), &[json, ("NGSILD-EntityMap", &map)], None).await?;
            expect_that!(following.status(), eq(StatusCode::OK), "{path} from {opening}");
            for (zone, average) in zones {
                let average_of = format!("{answered}.speed.avg['{zone}'][0][0]");
                for answer in [&first, &following] {
                    expect_that!(answer.body(), json_equals(&average_of, *average), "{path} from {opening}, {zone}");
                }
            }
            expect_that!(following.body(), eq(first.body()), "{path} from {opening}");
        }
    }
    Ok(())
}
