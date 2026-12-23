//! A key that names a time groups by a bucket alone.

use andromeda_test_suite::{
    body_json::{json_contains_text, json_equals},
    broker,
    grouped_averages::{expect_averages, expect_no_group},
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: Retrieve and Query as `groupedValues` avg, over GET and over POST, answer 400 `InvalidRequest` naming the key and
/// the bucket it lacks for each of observedAt, createdAt, modifiedAt and deletedAt as a term without a bucket, alone, after
/// unitCode and spelled as its IRI, and 400 `InvalidRequest` naming the key for expiresAt and for observedAt[hour], while
/// observedAt;month and zone.observedAt answer their groups
/// Clause: 4.5.1, 4.8, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Clause 4.5.1 bars the terms the Core
/// `@context` defines as non-reified Properties as Attribute names, so no value is ever in effect under such a key
#[gtest]
#[tokio::test]
async fn a_ext_agg_9621_a_key_that_names_a_time_groups_by_a_bucket_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let zone = r#""zone": [{"type": "Property", "value": "north", "observedAt": "2026-11-06T06:00:00Z"}]"#;
    hold(&broker, &room, &format!("{SPEEDS}, {zone}")).await?;
    for time in ["observedAt", "createdAt", "modifiedAt", "deletedAt"] {
        let iri = format!("https://uri.etsi.org/ngsi-ld/{time}");
        for (grouping, named) in [
            (time.to_owned(), time.to_owned()),
            (format!("unitCode,{time}"), time.to_owned()),
            (format!("\"{iri}\""), format!("\"{iri}\"")),
        ] {
            expect_no_group(&broker, &room, &grouping, ("InvalidRequest", &named)).await?;
        }
        let body = format!(
            r#"{{"type": "Query", "entities": [{{"type": "{}"}}], "temporalQ": {{"timerel": "after", "timeAt": "2026-11-06T00:00:00Z"}},
            "aggrParams": {{"aggrMethods": "avg", "aggrGroupBy": "unitCode,{time}"}}}}"#,
            room.entity_type
        );
        let posted = raw_temporal::query_by_post(&broker, &[("format", "groupedValues")], &body).await?;
        expect_that!(posted.status(), eq(StatusCode::BAD_REQUEST), "{time}: {:?}", posted.body());
        expect_that!(
            posted.body(),
            json_equals("$.type", "https://uri.etsi.org/ngsi-ld/errors/InvalidRequest"),
            "{time}"
        );
        for said in [format!("'{time}'"), "takes a bucket".to_owned()] {
            expect_that!(posted.body(), json_contains_text("$.detail", &said), "{time}");
        }
    }
    for key in ["expiresAt", "observedAt[hour]"] {
        expect_no_group(&broker, &room, key, ("InvalidRequest", key)).await?;
    }
    expect_averages(&broker, &room, "observedAt;month", &[("2026-11-01T00:00:00Z", 20.0)]).await?;
    expect_averages(&broker, &room, "zone.observedAt", &[("2026-11-06T06:00:00Z", 20.0)]).await
}
