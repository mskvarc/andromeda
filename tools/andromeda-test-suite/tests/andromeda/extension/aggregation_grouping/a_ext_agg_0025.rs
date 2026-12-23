//! A key into a value groups each period and each dataset by the value in effect.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    namespace::Namespace,
    room_readings::{Room, WINDOW},
    zoned_rooms::hold,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: a grouped temporal retrieve and query with aggrGroupBy=address[city],observedAt;hour, a period of two hours and the
/// datasets A and `@none` over a Room read at 08:30 and 09:30 in Delft and at 10:30 in Leiden answer each reading in the
/// period from 08:00 or 10:00, under its city and under its hour, apart for the dataset A and the default one
/// Clause: 4.9, 4.5.5, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The periods
/// of `aggrPeriodDuration` and the buckets of a time key stand beside a key into a value as they do beside a whole one
#[gtest]
#[tokio::test]
async fn a_ext_agg_0025_a_key_into_a_value_groups_each_period_and_dataset() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let dataset = namespace.dataset_id("Dataset", "A")?.to_string();
    let attributes = format!(
        r#""speed": [
            {{"type": "Property", "value": 10, "observedAt": "2026-11-06T08:30:00Z"}},
            {{"type": "Property", "value": 20, "observedAt": "2026-11-06T09:30:00Z"}},
            {{"type": "Property", "value": 40, "observedAt": "2026-11-06T09:30:00Z", "datasetId": "{dataset}"}},
            {{"type": "Property", "value": 60, "observedAt": "2026-11-06T10:30:00Z", "datasetId": "{dataset}"}}],
        "address": [
            {{"type": "Property", "value": {{"city": "Delft"}}, "observedAt": "2026-11-06T08:00:00Z"}},
            {{"type": "Property", "value": {{"city": "Leiden"}}, "observedAt": "2026-11-06T10:00:00Z"}}]"#
    );
    hold(&broker, &room, &attributes).await?;
    for (datasets, readings) in [
        (
            "@none",
            [("Delft", "08", 10, "2026-11-06T08:00:00Z"), ("Delft", "09", 20, "2026-11-06T08:00:00Z")],
        ),
        (
            dataset.as_str(),
            [("Delft", "09", 40, "2026-11-06T08:00:00Z"), ("Leiden", "10", 60, "2026-11-06T10:00:00Z")],
        ),
    ] {
        let grouping = [
            ("attrs", "speed"),
            ("datasetId", datasets),
            ("format", "groupedValues"),
            ("aggrMethods", "avg"),
            ("aggrPeriodDuration", "PT2H"),
            ("aggrGroupBy", "address[city],observedAt;hour"),
        ];
        for (answer, answered) in room.read(&broker, &[WINDOW.as_slice(), &grouping].concat()).await? {
            expect_that!(answer.status(), eq(StatusCode::OK), "{answered} {datasets}");
            for (city, hour, average, start) in readings {
                let periods = format!("{answered}.speed.avg.{city}['2026-11-06T{hour}:00:00Z']");
                expect_that!(answer.body(), json_count(&periods, 1), "{answered} {datasets} {hour}");
                expect_that!(answer.body(), json_equals(&format!("{periods}[0][0]"), average), "{answered} {datasets} {hour}");
                expect_that!(answer.body(), json_equals(&format!("{periods}[0][1]"), start), "{answered} {datasets} {hour}");
            }
        }
    }
    Ok(())
}
