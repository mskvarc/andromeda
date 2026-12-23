//! The periods of a retrieval without a window start with the Entity at a source that aggregates nothing.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode, header::HeaderName};
use ngsi_ld::model::ErrorType;

/// Pins: a source has temperatures of Room 1 at 08:00, 09:00 and 12:00 and a humidity at 04:00, and nothing of Room 2, which
/// broker A holds with the same readings. It answers `aggregatedValues` with 501, or answers the instances where it is
/// asked for the aggregates. Retrieve Temporal Evolution of each Room without a window as `aggregatedValues` totalCount
/// under aggrPeriodDuration=PT5H and attrs=temperature answers the periods from 04:00 to 09:00 with one temperature and
/// from 09:00 to 14:00 with two, and no `NGSILD-Warning`
/// Clause: 4.5.19.1, 5.7.3.4, 6.3.7
/// Recorded: a source that supports no aggregated representation answers the normalized one, whose earliest instance says
/// where its part starts
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7703_the_periods_start_with_the_entity_at_a_source_without_aggregates() -> Result<()> {
    for refuses in [true, false] {
        let namespace = Namespace::fresh();
        // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
        let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
        let source = ContextSource::start().await?;
        let temperatures = [8, 9, 12].map(|hour| Reading::new("temperature", 20, hour)).to_vec();
        let whole = [vec![Reading::new("humidity", 40, 4)], temperatures.clone()].concat();
        let (there, here) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
        here.hold(&broker, &whole).await?;
        for (room, held) in [(&there, true), (&here, false)] {
            let path = format!("/a/ngsi-ld/v1/temporal/entities/{}", room.id);
            let request = || SourceRequest::new(Method::GET, &path);
            if refuses {
                let unsupported = source_answer::problem_without_detail(ErrorType::OperationNotSupported, "no aggregates", Some(501));
                source
                    .answer_when(
                        request().query("format", "aggregatedValues").priority(1),
                        source_answer::problem(StatusCode::NOT_IMPLEMENTED, &unsupported),
                    )
                    .await?;
            }
            if held {
                source
                    .answer_when(
                        request().query_containing("attrs", "temperature").priority(2),
                        source_answer::temporal_entity(&room.evolution(&temperatures)?),
                    )
                    .await?;
                source
                    .answer_when(request().priority(3), source_answer::temporal_entity(&room.evolution(&whole)?))
                    .await?;
            } else {
                let missing = source_answer::problem_without_detail(ErrorType::ResourceNotFound, "no such room", Some(404));
                source
                    .answer_when(request().priority(2), source_answer::problem(StatusCode::NOT_FOUND, &missing))
                    .await?;
            }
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
            ("format", "aggregatedValues"),
            ("aggrMethods", "totalCount"),
            ("aggrPeriodDuration", "PT5H"),
            ("attrs", "temperature"),
        ];
        for room in [&there, &here] {
            let answer = raw_temporal::retrieve(&broker, &room.id, &asking).await?;
            let asked = format!("{}, refuses: {refuses}", room.id);
            expect_that!(answer.status(), eq(StatusCode::OK), "{asked}");
            expect_that!(answer.headers().get(HeaderName::from_static("ngsild-warning")), none(), "{asked}");
            expect_that!(answer.body(), json_count("$.temperature.totalCount", 2), "{asked}");
            for (position, (count, start)) in [(1, "04"), (2, "09")].into_iter().enumerate() {
                let triple = format!("$.temperature.totalCount[{position}]");
                expect_that!(answer.body(), json_equals(&format!("{triple}[0]"), count), "{asked}");
                expect_that!(
                    answer.body(),
                    json_equals(&format!("{triple}[1]"), format!("2026-11-06T{start}:00:00Z")),
                    "{asked}"
                );
            }
        }
    }
    Ok(())
}
