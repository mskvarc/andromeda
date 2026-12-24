//! The pages of a Retrieve under `lastN` serve `lastN` of each Attribute and no more, however long a source's history is.

use andromeda_test_suite::{
    body_json::json_exists,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    followed_link,
    link_header::{link, link_target},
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
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value};

/// The hours `page`, in `temporalValues`, holds of `attribute`.
fn hours(page: &[u8], attribute: &str) -> Result<Vec<i64>> {
    let page: Value = sonic_rs::from_slice(page)?;
    let values = page.pointer([attribute, "values"]).and_then(|values| values.as_array());
    Ok(values
        .into_iter()
        .flatten()
        .filter_map(|pair| pair.get(0).and_then(JsonValueTrait::as_i64))
        .collect())
}

/// Pins: a source that answers two instances of each Attribute at once holds temperatures at every hour from 12:00 to
/// 20:00 and humidities at 05:00, 06:00 and 07:00. The pages of Retrieve Temporal Evolution with lastN=3 before 23:00,
/// each followed by its `next`, hold the temperatures of 20:00, of 19:00, of 18:00 and then none, with the three
/// humidities on the last page, and name the humidity on the ones before. Once the temperature has had its three, the source is asked for the humidity alone
/// Clause: 5.7.3.4, 6.3.10, Table 6.19.3.1-1
/// Recorded: "Only the last n Attribute instances (under the concerned time interval) shall be retrieved", for each
/// Attribute, and clause 6.3.10 limits what one response holds and not what is retrieved
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7701_the_pages_under_last_n_serve_no_attribute_more_than_its_last_n() -> Result<()> {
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
    // What the source holds past a page is asked for by its latest instances.
    source
        .answer_when(request().query("lastN", 1).priority(1), source_answer::temporal_entity(&holding(&[12], &[7])?))
        .await?;
    for (before, temperatures, stop) in [
        ("T23:", [19, 20], "T19:00:00Z"),
        ("T20:", [18, 19], "T18:00:00Z"),
        ("T19:", [17, 18], "T17:00:00Z"),
    ] {
        let range = HeaderValue::from_str(&format!("DateTime 2026-11-06T23:00:00Z-2026-11-06{stop}/3"))?;
        source
            .answer_when(
                request().query_containing("timeAt", before).priority(2),
                source_answer::partial_temporal_entity(&holding(&temperatures, &[])?, range),
            )
            .await?;
    }
    let last = || request().query_containing("timeAt", "T18:");
    source
        .answer_when(last().priority(2), source_answer::temporal_entity(&holding(&[], &[5, 6, 7])?))
        .await?;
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
    let mut page = raw_temporal::retrieve(&broker, &room.id, &asking).await?;
    for temperature in [20, 19, 18] {
        expect_that!(page.status(), eq(StatusCode::PARTIAL_CONTENT), "{temperature}");
        expect_that!(hours(page.body(), "temperature")?, container_eq([temperature]));
        expect_that!(hours(page.body(), "humidity")?, is_empty(), "{temperature}");
        expect_that!(page.body(), json_exists("$.humidity"), "{temperature}");
        let next = link(page.headers())?.or_fail()?;
        page = broker.send_unchecked(followed_link::request(&broker, &next, &RelationType::Next)?).await?;
    }
    expect_that!(page.status(), eq(StatusCode::OK));
    expect_that!(link_target(page.headers(), &RelationType::Next)?, none());
    expect_that!(hours(page.body(), "temperature")?, is_empty());
    expect_that!(hours(page.body(), "humidity")?, container_eq([5, 6, 7]));
    let page = || last().query("lastN", 3);
    expect_that!(source.received_matching(&page()).await?, len(eq(1)));
    expect_that!(source.received_matching(&page().query("attrs", "humidity")).await?, len(eq(1)));
    Ok(())
}
