//! A filtered temporal capture keeps the older instances of what it selected where a source answers lastN in pages.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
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

/// Pins: broker-f holds Room 1 with a temperature of 14 and an earlier humidity of 7, 8 and 9, Room 3 with a temperature
/// of 5 and a humidity of 7, and a humidity of 7 of Room 4, and a source answers the temperatures of 12 and 13 of Room 2
/// and of 13 of Room 4 with a 206 cut at 12:00, and 11 of Room 2 before it. A Snapshot whose one temporal query has
/// `lastN` 2 and q temperature>10 holds the 14 of Room 1 with the last two of its humidity, observed hours before the cut,
/// the 12 and 13 of Room 2, and the 13 of Room 4, and no Room 3. Under `splitEntities` true it holds the humidity of
/// Room 4 too, whose temperature the source holds; under false the filter leaves the part held here out
/// Clause: 5.16.1.4, 5.7.4.4, 5.2.21, 6.3.10
/// Recorded: "all pages are to be retrieved completely", so the filter selects over the window the query asked for, and
/// not over the part of it a later page is read from
#[gtest]
#[tokio::test]
async fn n_snp_cre_9516_a_filter_selects_over_the_whole_window_where_a_source_pages_backwards() -> Result<()> {
    let bounded = broker::client(BrokerRole::F)?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let temperature = |value| Reading::new("temperature", i64::from(value), value);
    let humidity = |hour| Reading::new("humidity", i64::from(hour), hour);
    for (splitting, joined) in [(EntitySplitting::Split, vec![7]), (EntitySplitting::Whole, vec![])] {
        let namespace = Namespace::fresh();
        let source = ContextSource::start().await?;
        let room = |number| Room::of(&namespace, number);
        room(1)?.hold(&bounded, &[temperature(14), humidity(7), humidity(8), humidity(9)]).await?;
        room(3)?.hold(&bounded, &[Reading::new("temperature", 5, 14), humidity(7)]).await?;
        room(4)?.hold(&bounded, &[humidity(7)]).await?;
        let recent = [
            room(2)?.evolution(&[temperature(12), temperature(13)])?,
            room(4)?.evolution(&[temperature(13)])?,
        ];
        let cut = HeaderValue::from_static("DateTime 2026-11-06T13:00:00Z-2026-11-06T12:00:00Z/2");
        for (request, answer) in [
            (
                SourceRequest::new(Method::GET, path).query("offset", 2).priority(1),
                source_answer::temporal_entities(&[]),
            ),
            (
                SourceRequest::new(Method::GET, path).query("timerel", "after").priority(2),
                source_answer::partial_temporal_entities(&recent, cut),
            ),
            (
                SourceRequest::new(Method::GET, path).priority(3),
                source_answer::temporal_entities(&[room(2)?.evolution(&[temperature(11)])?]),
            ),
        ] {
            source.answer_when(request, answer).await?;
        }
        bounded
            .registrations()
            .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&bounded).registration(&namespace.registration_id(1)?);
        let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
        let last_two = window.clone().with_last_n(NonZeroU64::new(2).or_fail()?);
        let room_type = room(1)?.entity_type;
        let snapshot_id = capture(
            &bounded,
            &namespace,
            [QueryDocument::temporal_builder(last_two)
                .entities([room_type.as_str()])
                .q(q::attr("temperature").gt(10))
                .split_entities(splitting)
                .build()?],
        )
        .await?;
        let reader = bounded.with_accept(Accept::any());
        for (attribute, held) in [("temperature", [vec![14], vec![12, 13], vec![13]]), ("humidity", [vec![8, 9], vec![], joined])] {
            let expected: Vec<_> = [1, 2, 4]
                .into_iter()
                .zip(held)
                .map(|(number, held)| Ok((room(number)?.id, held)))
                .collect::<Result<_>>()?;
            expect_that!(
                values(reader.on_snapshot(&snapshot_id).temporal(), &room_type, attribute, window.clone()).await?,
                eq(&expected),
                "{attribute} under {splitting:?}"
            );
        }
        bounded.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
