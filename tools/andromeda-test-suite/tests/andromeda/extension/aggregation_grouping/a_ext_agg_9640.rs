//! Two keys that read as one text are one group of a window without a start.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: over a Room whose speeds are 10 at 07:00, 20 at 09:00 and 30 at 11:00 and whose zone is a String holding an IRI
/// from 06:00 and a `VocabProperty` of the same IRI, for which the `@context` has no term, from 10:00, Retrieve without a
/// time relation, and Retrieve and Query before 12:00, as `groupedValues` avg by zone answer the one group of that IRI with
/// the one average 20
/// Clause: 4.5.19, 4.5.19.1, 4.5.20, 6.18.3.2, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. A
/// request without `aggrPeriodDuration` has one period, which a window without a start opens at the earliest instance
#[gtest]
#[tokio::test]
async fn a_ext_agg_9640_two_keys_that_read_alike_are_one_group_of_a_window_without_a_start() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let iri = format!("https://example.org/{namespace}/red");
    let zones = format!(
        r#""zone": [{{"type": "Property", "value": "{iri}", "observedAt": "2026-11-06T06:00:00Z"}},
        {{"type": "VocabProperty", "vocab": "{iri}", "observedAt": "2026-11-06T10:00:00Z"}}]"#
    );
    hold(&broker, &room, &format!("{SPEEDS}, {zones}")).await?;
    let grouped = [("attrs", "speed"), ("format", "groupedValues"), ("aggrMethods", "avg"), ("aggrGroupBy", "zone")];
    let before = [&[("timerel", "before"), ("timeAt", "2026-11-06T12:00:00Z")], grouped.as_slice()].concat();
    let mut answers = vec![(raw_temporal::retrieve(&broker, &room.id, &grouped).await?, "$")];
    answers.extend(room.read(&broker, &before).await?);
    for (answer, answered) in answers {
        let groups = format!("{answered}.speed.avg");
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}: {:?}", answer.body());
        expect_that!(answer.body(), json_count(&groups, 1), "{groups}: {:?}", answer.body());
        expect_that!(answer.body(), json_count(&format!("{groups}['{iri}']"), 1), "{groups}: {:?}", answer.body());
        expect_that!(answer.body(), json_equals(&format!("{groups}['{iri}'][0][0]"), 20), "{groups}");
    }
    Ok(())
}
