//! An aggregate over an Attribute that was recorded nowhere is refused, whichever broker holds the Entity.

use andromeda_test_suite::{
    body_json::{json_contains_text, json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// The path both brokers answer a query at.
const PATH: &str = "/ngsi-ld/v1/temporal/entities";

/// A window past every reading.
const LATER: [(&str, &str); 2] = [("timerel", "after"), ("timeAt", "2026-11-06T23:00:00Z")];

/// Pins: over a Room whose temperatures broker B alone holds, in a tenant of broker A that recorded none, Query and
/// Retrieve Temporal Evolution as `aggregatedValues` max over the temperature and an Attribute neither broker ever
/// recorded answer 400 `InvalidRequest` naming that Attribute, asked for by attrs, by pick and by attrs under
/// `splitEntities`. Over the temperature alone, in a window after its last reading, Query answers no Room and Retrieve 404.
/// `totalCount` over both Attributes answers 200. Broker B is asked about a name alone where nothing accounts for it and
/// the request it refused named another too, or where it was told no name
/// Clause: 5.7.4.4, 5.7.3.4, 4.5.19.1
/// Recorded: "if an aggregated temporal representation is requested and any of the requested Attributes is not eligible for
/// at least one of the aggregation methods specified in the request parameters, then an error of type `InvalidRequest`
/// shall be raised". An Attribute without a history has no data type, and only the counting methods take every one
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7547_an_attribute_that_was_recorded_nowhere_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let readings = [Reading::new("temperature", 20, 8), Reading::new("temperature", 22, 9)];
    room.hold(&broker::client(BrokerRole::B)?, &readings).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, relay.endpoint().clone(), None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let missing = namespace.attribute("missing")?.to_string();
    let both = format!("temperature,{missing}");
    let picked = format!("id,type,{both}");
    let (maximum, count) = (("aggrMethods", "max"), ("aggrMethods", "totalCount"));
    let (attrs, pick, split) = (("attrs", both.as_str()), ("pick", picked.as_str()), ("splitEntities", "true"));
    let present = ("attrs", "temperature");
    // The requests broker B is sent for the query and for the retrieval, and what they answer when they aren't refused.
    for (window, asked, (queried, retrieved), answer) in [
        (WINDOW, &[maximum, attrs][..], (3, 3), None),
        (WINDOW, &[maximum, pick], (3, 2), None),
        (WINDOW, &[maximum, attrs, split], (3, 3), None),
        (LATER, &[maximum, attrs], (4, 4), None),
        (LATER, &[maximum, present], (1, 1), Some((StatusCode::NOT_FOUND, 0))),
        (LATER, &[maximum, present, split], (3, 1), Some((StatusCode::NOT_FOUND, 0))),
        (WINDOW, &[count, attrs], (1, 1), Some((StatusCode::OK, 1))),
    ] {
        let asking = [window.as_slice(), &[("format", "aggregatedValues")], asked].concat();
        let retrieving = asking.iter().copied().filter(|parameter| *parameter != split).collect::<Vec<_>>();
        let querying = [asking.as_slice(), &[("type", room.entity_type.as_str())]].concat();
        let retrieval = format!("{PATH}/{}", room.id);
        let to = |path: &str| SourceRequest::new(Method::GET, path);
        let before = (
            relay.received_matching(&to(PATH)).await?.len(),
            relay.received_matching(&to(&retrieval)).await?.len(),
        );
        let query = raw_temporal::query(&broker, &querying).await?;
        let retrieve = raw_temporal::retrieve(&broker, &room.id, &retrieving).await?;
        let sent = (
            relay.received_matching(&to(PATH)).await?.len() - before.0,
            relay.received_matching(&to(&retrieval)).await?.len() - before.1,
        );
        expect_that!(sent, eq((queried, retrieved)), "{asking:?}");
        if let Some((status, rooms)) = answer {
            expect_that!(query.status(), eq(StatusCode::OK), "{asking:?}");
            expect_that!(query.body(), json_count("$", rooms), "{asking:?}");
            expect_that!(retrieve.status(), eq(status), "{asking:?}");
        } else {
            for refused in [&query, &retrieve] {
                expect_that!(refused.status(), eq(StatusCode::BAD_REQUEST), "{asking:?}");
                let error = "https://uri.etsi.org/ngsi-ld/errors/InvalidRequest";
                expect_that!(refused.body(), json_equals("$.type", error), "{asking:?}");
                expect_that!(refused.body(), json_contains_text("$.detail", &missing), "{asking:?}");
            }
        }
    }
    Ok(())
}
