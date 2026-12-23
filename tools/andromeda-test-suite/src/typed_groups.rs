//! Rooms whose `speed` and Relationship `near` are counted by the type of the Room, read through Retrieve Temporal
//! Evolution and Query Temporal Evolution of Entities alike.
//!
//! Grouping is an Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
//! `groupedValues` format, and the `temporal_aggregation_grouping` extension adds them.

use crate::{
    body_json::{json_contains_text, json_count, json_equals},
    broker::BrokerClient,
    room_readings::{Room, WINDOW},
};
use googletest::prelude::*;
use http::StatusCode;

/// The Relationship `near` of the Room at 08:00.
pub const NEAR: &str = r#""near": [{"type": "Relationship", "object": "urn:ngsi-ld:Room:near", "observedAt": "2026-11-06T08:00:00Z"}]"#;

/// The query of the count of every instance over the window every Room is read over, grouped by the type.
const fn counts_by_type() -> [(&'static str, &'static str); 5] {
    let [relation, opening] = WINDOW;
    [
        relation,
        opening,
        ("format", "groupedValues"),
        ("aggrMethods", "totalCount"),
        ("aggrGroupBy", "type"),
    ]
}

/// Requires the reads to answer, for each attribute of `counts`, its count under the one group its `type` names the Room
/// by.
///
/// # Errors
///
/// Returns the error of a request that cannot be written, sent or answered.
pub async fn expect_counts_by_type(broker: &BrokerClient, room: &Room, counts: &[(&str, i64)]) -> Result<()> {
    let named = room.entity_type.as_str();
    for (answer, answered) in room.read(broker, &counts_by_type()).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{} at {answered}: {:?}", room.id, answer.body());
        expect_that!(answer.body(), json_equals(&format!("{answered}.type"), named), "{} at {answered}", room.id);
        for (attribute, count) in counts {
            let groups = format!("{answered}.{attribute}.totalCount");
            expect_that!(answer.body(), json_count(&groups, 1), "{groups} of {}", room.id);
            expect_that!(
                answer.body(),
                json_equals(&format!("{groups}['{named}'][0][0]"), *count),
                "{groups} of {}",
                room.id
            );
        }
    }
    Ok(())
}

/// Requires the reads to answer 400 `BadRequestData` naming the key `type`.
///
/// # Errors
///
/// As for [`expect_counts_by_type`].
pub async fn expect_no_type_group(broker: &BrokerClient, room: &Room) -> Result<()> {
    for (answer, answered) in room.read(broker, &counts_by_type()).await? {
        expect_that!(answer.status(), eq(StatusCode::BAD_REQUEST), "{} at {answered}: {:?}", room.id, answer.body());
        expect_that!(
            answer.body(),
            json_equals("$.type", "https://uri.etsi.org/ngsi-ld/errors/BadRequestData"),
            "{} at {answered}",
            room.id
        );
        expect_that!(answer.body(), json_contains_text("$.detail", "'type'"), "{} at {answered}", room.id);
    }
    Ok(())
}
