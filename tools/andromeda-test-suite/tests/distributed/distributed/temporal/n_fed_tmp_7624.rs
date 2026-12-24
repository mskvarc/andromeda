//! An aggregate over a filtered history longer than a page of its source counts all of it.

use andromeda_test_suite::{
    body_json::{json_absent, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    filtered_history::{OTHERS, Others, evolution},
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// Pins: broker B holds a Room with 450 `other` from 09:00 on between the levels 9 at 08:00, 1 at 08:30, 8 at 11:00 and 2 at
/// 21:00, the Scope /a from 07:00 to 08:30 and the location (9, 0) at 08:00, and broker A the same Room with the same
/// readings, but for the `other`. Query Temporal Evolution as `aggregatedValues` totalCount with `q=level>4`, with
/// `scopeQ=/a` and with a geoquery near (9, 0) counts the 450, the levels 9 and 8 of either broker with the `q` and all
/// eight with the others, and one location of each with the geoquery. With `q=level>4|other==7` it counts as with
/// `q=level>4`, and with `attrs=other` and `q=level>4` the 450 alone. The requests broker B is sent with a filter are three,
/// however many pages its history has
/// Clause: 5.7.4.4, 6.3.10
/// Recorded: the clause selects an Entity by its instances in the interval of the query, and answers "only the Attribute
/// instances [...] which meet the temporal, query and geoquery restrictions" of that interval
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7624_a_filter_selects_an_entity_once_for_every_page_of_its_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let whole = evolution(&room, Others::Held)?;
    broker::client(BrokerRole::B)?.temporal().create_or_update(&whole).send().await?;
    broker.temporal().create_or_update(&evolution(&room, Others::Absent)?).send().await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, relay.endpoint().clone(), None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);

    let near = [
        ("georel", "near;maxDistance==1000"),
        ("geometry", "Point"),
        ("coordinates", "[9,0]"),
        ("geoproperty", "location"),
    ];
    let counting = [
        ("type", room.entity_type.as_str()),
        ("format", "aggregatedValues"),
        ("aggrMethods", "totalCount"),
    ];
    for (filter, others, levels, locations) in [
        (&[("q", "level>4")][..], Some(OTHERS), Some(4), Some(4)),
        (&[("scopeQ", "/a")], Some(OTHERS), Some(8), Some(4)),
        (&near, Some(OTHERS), Some(8), Some(2)),
        (&[("q", "level>4|other==7")], Some(OTHERS), Some(4), Some(4)),
        (&[("q", "level>4"), ("attrs", "other")], Some(OTHERS), None, None),
    ] {
        let answer = raw_temporal::query(&broker, &[WINDOW.as_slice(), &counting, filter].concat()).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{filter:?}");
        for (attribute, counted) in [("other", others), ("level", levels), ("location", locations)] {
            match counted {
                Some(counted) => {
                    let path = format!("$[0].{attribute}.totalCount[0][0]");
                    expect_that!(answer.body(), json_equals(&path, counted), "{attribute} of {filter:?}");
                }
                None => expect_that!(answer.body(), json_absent(&format!("$[0].{attribute}")), "{attribute} of {filter:?}"),
            }
        }
    }
    let filtered = SourceRequest::new(Method::GET, "/ngsi-ld/v1/temporal/entities").query("scopeQ", "/a");
    expect_that!(relay.received_matching(&filtered).await?, len(eq(3)));
    Ok(())
}
