//! An aggregate of a listed Attribute gathers the instances of no other, and no Entity or type goes missing for it.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals, json_includes},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::{numbered_rooms_at, rooms_at},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::model::Lossless;

/// The path the source without aggregates answers a query at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// The path broker B answers a query at.
const BROKER_PATH: &str = "/ngsi-ld/v1/temporal/entities";

/// Pins: Query Temporal Evolution under `splitEntities` with attrs=temperature, as `aggregatedValues` max and totalCount,
/// over Rooms broker A holds temperatures of (but of Room 3, a humidity), counts and compares
/// 1. those broker B holds too, beside its humidities;
/// 2. its own alone, where broker B holds humidities, and names the further type broker B gives the Room;
/// 3. those of broker B alone;
/// 4. those of either dataset, or of the one `datasetId` names;
/// 5. its own alone, where a source that answers 501 to aggregates holds humidities, and names that source's further type;
/// 6. those of that source too, one of them past the end of its 206.
///
/// Broker B and the source are sent `attrs` with every request for more than the latest instance of each Attribute, and
/// none names a Room whose temperatures they don't hold. Room 7, whose temperature is of the other dataset, is answered by
/// `id` and `type` under `datasetId`
/// Clause: 5.7.4.4, 4.5.19, 4.16, 6.3.7, 6.3.10
/// Recorded: `attrs` is removed from a split query before it is forwarded and applied to the Entities put together from
/// every part, so what a part has of other Attributes names a type of the Entity and nothing else
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7681_a_split_aggregate_gathers_the_listed_attribute_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let source = ContextSource::start().await?;
    let rooms: Vec<Room> = (1..=7).map(|number| Room::of(&namespace, number)).collect::<Result<_>>()?;
    let (room_type, hall_type) = (namespace.entity_type("Room")?, namespace.entity_type("Hall")?);
    let (one, other) = (namespace.dataset_id("Dataset", 1)?, namespace.dataset_id("Dataset", 2)?);
    let temperature = |value, hour| Reading::new("temperature", value, hour);
    let humidities: Vec<Reading> = (8..16).map(|hour| Reading::new("humidity", 40, hour)).collect();
    for (number, readings) in [
        (1, vec![temperature(20, 8), temperature(21, 9)]),
        (2, vec![temperature(20, 8)]),
        (3, vec![Reading::new("humidity", 41, 8)]),
        (4, vec![temperature(20, 8).within(&one)]),
        (5, vec![temperature(20, 8)]),
        (6, vec![temperature(20, 7)]),
    ] {
        rooms[number - 1].hold(&broker, &readings).await?;
    }
    for (number, readings) in [
        (1, [humidities.clone(), vec![temperature(25, 10)]].concat()),
        (3, vec![temperature(22, 10), temperature(23, 11)]),
        (4, [humidities, vec![temperature(26, 9).within(&other)]].concat()),
        (7, vec![temperature(27, 9).within(&other)]),
    ] {
        rooms[number - 1].hold(&broker_b, &readings).await?;
    }
    let humid = |id: &str| {
        format!(
            r#"{{"id": "{id}", "type": ["{room_type}", "{hall_type}"], "humidity": [{{"type": "Property", "value": 40, "observedAt": "2026-11-06T15:00:00Z"}}]}}"#
        )
    };
    let created = raw_temporal::create(&broker_b, &humid(&rooms[1].id.to_string())).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED));

    let asked = || SourceRequest::new(Method::GET, SOURCE_PATH);
    let latest = rooms[5].evolution(&[temperature(30, 11), Reading::new("humidity", 40, 15)])?;
    let latest = format!("[{}, {}]", humid(&rooms[4].id.to_string()), latest.render(Lossless::Normalized));
    let json = HeaderValue::from_static("application/json");
    let first = source_answer::partial_temporal_entities(
        &[rooms[5].evolution(&[temperature(28, 8), temperature(29, 9)])?],
        HeaderValue::from_static("DateTime 2026-11-06T00:00:00Z-2026-11-06T09:00:00Z/*"),
    );
    let rest = source_answer::temporal_entities(&[rooms[5].evolution(&[temperature(29, 9), temperature(30, 11)])?]);
    let gathering = || asked().query("attrs", "temperature").without_query("lastN").without_query("format");
    source
        .answer_when(asked().query("format", "aggregatedValues"), source_answer::status(StatusCode::NOT_IMPLEMENTED))
        .await?;
    source
        .answer_when(asked().query("lastN", "1"), source_answer::text(StatusCode::OK, json, &latest))
        .await?;
    source.answer_when(gathering().query("timeAt", "2026-11-06T00:00:00Z"), first).await?;
    source.answer_when(gathering().query("timeAt", "2026-11-06T09:00:00Z"), rest).await?;

    for registration in [
        rooms_at(&namespace, relay.endpoint().clone(), None)?,
        numbered_rooms_at(&namespace, 2, source.endpoint("a")?, None)?,
    ] {
        broker.registrations().register(&registration).send().await?;
    }
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .registration(&namespace.registration_id(2)?);

    let asking = [
        WINDOW.as_slice(),
        &[
            ("type", room_type.as_str()),
            ("format", "aggregatedValues"),
            ("aggrMethods", "max,totalCount"),
            ("splitEntities", "true"),
            ("attrs", "temperature"),
        ],
    ]
    .concat();
    let answer = raw_temporal::query(&broker, &asking).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    expect_that!(answer.headers().get("ngsild-warning"), none());
    expect_that!(answer.body(), json_count("$", 7));
    for (position, (max, count)) in [(25, 3), (20, 1), (23, 2), (0, 0), (20, 1), (30, 4), (27, 1)].into_iter().enumerate() {
        let of = |member: &str| format!("$[{position}].{member}");
        expect_that!(answer.body(), json_equals(&of("id"), rooms[position].id.to_string()));
        expect_that!(answer.body(), json_absent(&of("humidity")));
        if position == 3 {
            expect_that!(answer.body(), json_count(&of("temperature"), 2));
            continue;
        }
        expect_that!(answer.body(), json_equals(&of("temperature.max[0][0]"), max));
        expect_that!(answer.body(), json_equals(&of("temperature.totalCount[0][0]"), count));
    }
    for position in [1, 4] {
        for named in [&room_type, &hall_type] {
            expect_that!(answer.body(), json_includes(&format!("$[{position}].type"), named.as_str()));
        }
    }
    let one = one.to_string();
    let narrowed = raw_temporal::query(&broker, &[asking.as_slice(), &[("datasetId", one.as_str())]].concat()).await?;
    expect_that!(narrowed.status(), eq(StatusCode::OK));
    expect_that!(narrowed.body(), json_count("$", 7));
    expect_that!(narrowed.body(), json_equals("$[3].temperature.totalCount[0][0]", 1));
    expect_that!(narrowed.body(), json_equals("$[6].id", rooms[6].id.to_string()));
    expect_that!(narrowed.body(), json_absent("$[6].temperature"));

    let unlisted = |request: SourceRequest| request.without_query("attrs").without_query("lastN").without_query("format");
    expect_that!(
        relay.received_matching(&unlisted(SourceRequest::new(Method::GET, BROKER_PATH))).await?,
        is_empty()
    );
    expect_that!(source.received_matching(&unlisted(asked())).await?, is_empty());
    let elsewhere = |request: SourceRequest, number: usize| request.query_containing("id", &rooms[number - 1].id).without_query("lastN");
    expect_that!(
        relay.received_matching(&elsewhere(SourceRequest::new(Method::GET, BROKER_PATH), 2)).await?,
        is_empty()
    );
    expect_that!(source.received_matching(&elsewhere(asked(), 5)).await?, is_empty());
    Ok(())
}
