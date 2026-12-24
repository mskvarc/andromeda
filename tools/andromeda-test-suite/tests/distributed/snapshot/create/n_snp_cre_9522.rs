//! A split temporal capture decides its filter over everything a source holds of the window, whichever page holds it.

use andromeda_test_suite::{
    broker,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method};
use ngsi_ld::{
    http::headers::Accept,
    query::{EntitySplitting, q, temporal_query::TemporalQuery},
    snapshot::QueryDocument,
};
use std::num::NonZeroU64;

/// Pins: broker A holds Room 1 with a temperature of 14 and an earlier humidity of 7, 8 and 9, Room 3 with a temperature
/// of 5 and a humidity of 7, and a humidity of 7 of Room 4. A source answers a temperature of 11 of Rooms 2 and 5 with a
/// 206 cut at 11:00, and past it temperatures of 12 and 13 and a humidity of 12 of Room 2, a temperature of 13 of Room 4
/// and a humidity of 12 of Room 5. A Snapshot whose one temporal query has `splitEntities` true, `lastN` 2 and q
/// temperature>10;humidity>5 holds the 14 of Room 1 and the last two of its humidity, the 12 and 13 of Room 2 and its
/// humidity, the 13 of Room 4 with the 7 held here, and the 11 and 12 of Room 5, whose two pages meet the filter together
/// alone, and no Room 3. The source is asked for the rest of the window from the cut, without the `lastN` of the query.
/// Room 4 isn't in its first answer, so it is asked once more, for the Scopes of Room 4 over the whole window beside the
/// latest instances
/// Clause: 5.16.1.4, 5.7.4.4, 5.2.21, 4.18, 6.3.10
/// Recorded: the filters "have to be applied after the Entity information from different Context Sources and local
/// information, if there is any, has been aggregated", and "all pages are to be retrieved completely", so what one page of
/// a source holds decides nothing alone, and `lastN` counts what the filters leave of every page
#[gtest]
#[tokio::test]
async fn n_snp_cre_9522_a_split_filter_is_decided_over_every_page_of_a_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let temperature = |value| Reading::new("temperature", i64::from(value), value);
    let humidity = |hour| Reading::new("humidity", i64::from(hour), hour);
    let room = |number| Room::of(&namespace, number);
    room(1)?.hold(&broker, &[temperature(14), humidity(7), humidity(8), humidity(9)]).await?;
    room(3)?.hold(&broker, &[Reading::new("temperature", 5, 14), humidity(7)]).await?;
    room(4)?.hold(&broker, &[humidity(7)]).await?;
    let earlier = [room(2)?.evolution(&[temperature(11)])?, room(5)?.evolution(&[temperature(11)])?];
    let rest = [
        room(2)?.evolution(&[temperature(11), temperature(12), temperature(13), humidity(12)])?,
        room(4)?.evolution(&[temperature(13)])?,
        room(5)?.evolution(&[temperature(11), humidity(12)])?,
    ];
    let resumed = SourceRequest::new(Method::GET, path).query_containing("timeAt", "2026-11-06T11:");
    let late_scopes = SourceRequest::new(Method::GET, path).query("lastN", "1").query("id", room(4)?.id);
    let cut = HeaderValue::from_static("DateTime 2026-11-06T11:00:00Z-2026-11-06T11:00:00Z/*");
    source.answer_when(resumed.clone().priority(1), source_answer::temporal_entities(&rest)).await?;
    source
        .answer_when(late_scopes.clone().priority(1), source_answer::temporal_entities(&rest[1..2]))
        .await?;
    source
        .answer_when(
            SourceRequest::new(Method::GET, path).priority(2),
            source_answer::partial_temporal_entities(&earlier, cut),
        )
        .await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let last_two = window.clone().with_last_n(NonZeroU64::new(2).or_fail()?);
    let room_type = room(1)?.entity_type;
    let snapshot_id = capture(
        &broker,
        &namespace,
        [QueryDocument::temporal_builder(last_two)
            .entities([room_type.as_str()])
            .q(q::attr("temperature").gt(10).and(q::attr("humidity").gt(5)).build()?)
            .split_entities(EntitySplitting::Split)
            .build()?],
    )
    .await?;
    let reader = broker.with_accept(Accept::any());
    for (attribute, held) in [
        ("temperature", [vec![14], vec![12, 13], vec![13], vec![11]]),
        ("humidity", [vec![8, 9], vec![12], vec![7], vec![12]]),
    ] {
        let expected: Vec<_> = [1, 2, 4, 5]
            .into_iter()
            .zip(held)
            .map(|(number, held)| Ok((room(number)?.id, held)))
            .collect::<Result<_>>()?;
        expect_that!(
            values(reader.on_snapshot(&snapshot_id).temporal(), &room_type, attribute, window.clone()).await?,
            eq(&expected),
            "{attribute}"
        );
    }
    let asked = source.received_on(Method::GET, path).await?;
    expect_that!(source.received_matching(&resumed).await?, len(eq(1)));
    expect_that!(source.received_matching(&late_scopes).await?, len(eq(1)));
    expect_that!(asked, len(eq(3)));
    expect_that!(
        source.received_matching(&SourceRequest::new(Method::GET, path).without_query("lastN")).await?,
        len(eq(2))
    );
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
