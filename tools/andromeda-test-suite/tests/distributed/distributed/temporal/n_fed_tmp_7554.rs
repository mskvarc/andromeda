//! The pages of a Retrieve under `lastN` serve an Attribute a source gives nothing of on the first of them.

use andromeda_test_suite::{
    body_json::{json_absent, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    followed_link,
    link_header::link,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::http::headers::RelationType;
use sonic_rs::{Value, json};

/// The readings of an Attribute in `temporalValues`, whose values are the hours they were observed at.
fn read_at(hours: &[u32]) -> Value {
    json!(
        hours
            .iter()
            .map(|hour| json!([hour, format!("2026-11-06T{hour:02}:00:00Z")]))
            .collect::<Vec<_>>()
    )
}

/// Pins: a source that answers two instances of each Attribute at once holds the temperatures of 12:00, 13:00 and 14:00 of
/// a Room and the humidities of 05:00 and 06:00. Its first answer to lastN=3 before 23:00 stops at 13:00 and doesn't name
/// the humidity. Retrieve Temporal Evolution with lastN=3 before 23:00 answers 206 with the temperature of 14:00, and its
/// `next` asks for lastN=3 again and answers 200 with the other temperatures and both humidities. Under
/// pick=id,type,humidity the first page holds neither and the next one both humidities. Under pick=id,type,pressure, which
/// the Room doesn't have, the first page is the whole answer
/// Clause: 5.7.3.4, 6.3.10, Table 6.19.3.1-1
/// Recorded: "Only the last n Attribute instances (under the concerned time interval) shall be retrieved", for each
/// Attribute. A partial answer says how far it reaches and need not name what it has nothing of
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7554_the_pages_under_last_n_serve_what_the_first_does_not_name() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let source = ContextSource::start().await?;
    let room = Room::of(&namespace, 1)?;
    let holding = |temperatures: &[u32], humidities: &[u32]| {
        let read =
            |attribute: &'static str, hours: &[u32]| -> Vec<Reading> { hours.iter().map(|hour| Reading::new(attribute, i64::from(*hour), *hour)).collect() };
        room.evolution(&[read("temperature", temperatures), read("humidity", humidities)].concat())
    };
    let path = format!("/a/ngsi-ld/v1/temporal/entities/{}", room.id);
    let request = || SourceRequest::new(Method::GET, &path);
    let stopping = HeaderValue::from_static("DateTime 2026-11-06T23:00:00Z-2026-11-06T13:00:00Z/3");
    for (request, answer) in [
        (
            request().query_containing("timeAt", "T23:").priority(1),
            source_answer::partial_temporal_entity(&holding(&[13, 14], &[])?, stopping),
        ),
        (request().query("lastN", 1).priority(2), source_answer::temporal_entity(&holding(&[13], &[6])?)),
        (request().priority(3), source_answer::temporal_entity(&holding(&[12, 13], &[5, 6])?)),
    ] {
        source.answer_when(request, answer).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let asking = [
        ("timerel", "before"),
        ("timeAt", "2026-11-06T23:00:00Z"),
        ("lastN", "3"),
        ("format", "temporalValues"),
    ];
    for (pick, temperatures) in [(None, true), (Some(("pick", "id,type,humidity")), false)] {
        let parameters: Vec<_> = asking.into_iter().chain(pick).collect();
        let first = raw_temporal::retrieve(&broker, &room.id, &parameters).await?;
        expect_that!(first.status(), eq(StatusCode::PARTIAL_CONTENT), "{pick:?}");
        expect_that!(first.body(), json_absent("$.humidity.values[0]"), "{pick:?}");
        let next = link(first.headers())?.or_fail()?;
        let second = broker.send_unchecked(followed_link::request(&broker, &next, &RelationType::Next)?).await?;
        expect_that!(second.status(), eq(StatusCode::OK), "{pick:?}");
        expect_that!(second.body(), json_equals("$.humidity.values", read_at(&[5, 6])), "{pick:?}");
        if temperatures {
            expect_that!(first.body(), json_equals("$.temperature.values", read_at(&[14])));
            expect_that!(second.body(), json_equals("$.temperature.values", read_at(&[12, 13])));
        }
    }
    let owed = request().query("lastN", 3).query_containing("timeAt", "T14:00:00");
    expect_that!(source.received_matching(&owed).await?, len(eq(1)));
    let parameters: Vec<_> = asking.into_iter().chain([("pick", "id,type,pressure")]).collect();
    let whole = raw_temporal::retrieve(&broker, &room.id, &parameters).await?;
    expect_that!(whole.status(), eq(StatusCode::OK));
    expect_that!(whole.body(), json_equals("$.id", room.id.to_string()));
    Ok(())
}
