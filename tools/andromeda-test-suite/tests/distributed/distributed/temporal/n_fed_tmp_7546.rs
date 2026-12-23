//! A source is asked where its aggregates lie only when its own answer doesn't say so.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// Pins: over a Room whose temperatures and humidities broker B alone holds, Query and Retrieve Temporal Evolution as
/// `aggregatedValues` max, over a window that leaves its end, its start or no side open, reach broker B with one request
/// each without a list and under attrs=temperature. Under pick=id,type,temperature Query sends two when the start isn't
/// open, the second for the latest instance of each Attribute, and three when it is, the third for the totalCount of the
/// temperature, which Retrieve sends as its second when a side is open. A pick of every Attribute broker B holds asks for
/// no totalCount
/// Clause: 4.5.19.1, 5.7.3.4, 5.7.4.4, 5.7.4.5
/// Recorded: a source that aggregated nothing but what the answer holds says with its own period where that lies
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7546_a_source_is_asked_for_a_period_only_when_its_answer_does_not_say_it() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too, and a source
    // that refuses its aggregates has every source asked for its instances.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let readings = [("temperature", 8), ("temperature", 12), ("humidity", 4), ("humidity", 17)];
    room.hold(
        &broker::client(BrokerRole::B)?,
        &readings.map(|(attribute, hour)| Reading::new(attribute, 20, hour)),
    )
    .await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, relay.endpoint().clone(), None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let path = "/ngsi-ld/v1/temporal/entities";
    let after = [("timerel", "after"), ("timeAt", "2026-11-06T00:00:00Z")];
    let before = [("timerel", "before"), ("timeAt", "2026-11-06T23:00:00Z")];
    let between = [
        ("timerel", "between"),
        ("timeAt", "2026-11-06T00:00:00Z"),
        ("endTimeAt", "2026-11-06T23:00:00Z"),
    ];
    let (attrs, one, every) = (
        ("attrs", "temperature"),
        ("pick", "id,type,temperature"),
        ("pick", "id,type,temperature,humidity"),
    );
    for (window, list, queried, retrieved) in [
        (&after[..], &[][..], (1, 0), (1, 0)),
        (&after, &[attrs], (1, 0), (1, 0)),
        (&after, &[one], (2, 0), (2, 1)),
        (&after, &[every], (2, 0), (1, 0)),
        (&before, &[], (1, 0), (1, 0)),
        (&before, &[attrs], (1, 0), (1, 0)),
        (&before, &[one], (3, 1), (2, 1)),
        (&before, &[every], (2, 0), (1, 0)),
        (&between, &[one], (2, 0), (1, 0)),
    ] {
        let asking = [window, &[("format", "aggregatedValues"), ("aggrMethods", "max")], list].concat();
        let querying = [asking.as_slice(), &[("type", room.entity_type.as_str())]].concat();
        for (expected, retrieving) in [(queried, false), (retrieved, true)] {
            let path = if retrieving { format!("{path}/{}", room.id) } else { path.to_owned() };
            let counting = || {
                SourceRequest::new(Method::GET, &path)
                    .query("aggrMethods", "totalCount")
                    .query("attrs", "temperature")
            };
            let to_the_path = || SourceRequest::new(Method::GET, &path);
            let sent = (
                relay.received_matching(&to_the_path()).await?.len(),
                relay.received_matching(&counting()).await?.len(),
            );
            let answer = if retrieving {
                raw_temporal::retrieve(&broker, &room.id, &asking).await?
            } else {
                raw_temporal::query(&broker, &querying).await?
            };
            expect_that!(answer.status(), eq(StatusCode::OK), "{path} {asking:?}");
            let requests = relay.received_matching(&to_the_path()).await?.len() - sent.0;
            let counts = relay.received_matching(&counting()).await?.len() - sent.1;
            expect_that!((requests, counts), eq(expected), "{path} {asking:?}");
        }
    }
    Ok(())
}
