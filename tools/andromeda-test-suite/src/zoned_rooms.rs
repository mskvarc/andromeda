//! A Room driven through zones, its `speed` read hourly and its `zone` recorded as it changes, whose parts the broker and
//! a context source hold in turn, and the average speed of each zone read through Retrieve Temporal Evolution and Query
//! Temporal Evolution of Entities alike.
//!
//! Grouping is an Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
//! `groupedValues` format, and the `temporal_aggregation_grouping` extension adds them.

use crate::{
    body_json::{json_absent, json_count, json_equals},
    broker::BrokerClient,
    context_source::ContextSource,
    raw_temporal,
    room_readings::Room,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use wiremock::ResponseTemplate;

/// The path a source registered under the prefix `a` answers Query Temporal Evolution of Entities at, and beneath which
/// it answers a retrieval.
pub const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// The `speed` of the Room: 10 at 07:00, 20 at 09:00 and 30 at 11:00.
pub const SPEEDS: &str = r#""speed": [
    {"type": "Property", "value": 10, "observedAt": "2026-11-06T07:00:00Z"},
    {"type": "Property", "value": 20, "observedAt": "2026-11-06T09:00:00Z"},
    {"type": "Property", "value": 30, "observedAt": "2026-11-06T11:00:00Z"}]"#;

/// The `zone` of the Room when it enters the north, at 08:00.
pub const NORTH: &str = r#""zone": [{"type": "Property", "value": "north", "observedAt": "2026-11-06T08:00:00Z"}]"#;

/// The `zone` of the Room when it enters the south, at 10:00.
pub const SOUTH: &str = r#""zone": [{"type": "Property", "value": "south", "observedAt": "2026-11-06T10:00:00Z"}]"#;

/// The `zone` of the Room: north from 08:00 and south from 10:00.
pub const ZONES: &str = r#""zone": [
    {"type": "Property", "value": "north", "observedAt": "2026-11-06T08:00:00Z"},
    {"type": "Property", "value": "south", "observedAt": "2026-11-06T10:00:00Z"}]"#;

/// The JSON of the evolution of `room` holding `attributes`.
fn evolution(room: &Room, attributes: &str) -> String {
    format!(r#"{{"id": "{}", "type": "{}", {attributes}}}"#, room.id, room.entity_type)
}

/// 200 OK holding the JSON `body`.
fn json(body: &str) -> ResponseTemplate {
    source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), body)
}

/// Creates `room` at `broker` with `attributes`.
///
/// # Errors
///
/// Returns an error when the broker does not create it.
pub async fn hold(broker: &BrokerClient, room: &Room, attributes: &str) -> Result<()> {
    let created = raw_temporal::create(broker, &evolution(room, attributes)).await?;
    verify_that!(created.status(), eq(StatusCode::CREATED))?;
    Ok(())
}

/// A source holding no Room but the parts [`answer`] gives it: every other query it answers with an empty array.
///
/// # Errors
///
/// Returns the error of starting it.
pub async fn source() -> Result<ContextSource> {
    let source = ContextSource::start().await?;
    let any_other = SourceRequest::new(Method::GET, SOURCE_PATH).priority(9);
    source.answer_when(any_other, json("[]")).await?;
    Ok(source)
}

/// Has `source` answer Retrieve and Query of `room` with `attributes` when the request names the one Attribute `named`
/// over the time relation `relation`.
///
/// # Errors
///
/// Returns an error when the source does not serve.
pub async fn answer(source: &ContextSource, room: &Room, named: &str, relation: &str, attributes: &str) -> Result<()> {
    let held = evolution(room, attributes);
    let asking = |path: &str| SourceRequest::new(Method::GET, path).query("attrs", named).query("timerel", relation);
    source.answer_when(asking(&format!("{SOURCE_PATH}/{}", room.id)), json(&held)).await?;
    source
        .answer_when(asking(SOURCE_PATH).query("id", &room.id), json(&format!("[{held}]")))
        .await?;
    Ok(())
}

/// Has `source` answer Retrieve and Query of `room` with `attributes` when the request names the one Attribute zone over
/// the time relation `relation` of `instant`.
///
/// # Errors
///
/// Returns an error when the source does not serve.
pub async fn answer_zone(source: &ContextSource, room: &Room, (relation, instant): (&str, &str), attributes: &str) -> Result<()> {
    let held = evolution(room, attributes);
    let asking = |path: &str| {
        SourceRequest::new(Method::GET, path)
            .query("attrs", "zone")
            .query("timerel", relation)
            .query("timeAt", instant)
    };
    source.answer_when(asking(&format!("{SOURCE_PATH}/{}", room.id)), json(&held)).await?;
    source
        .answer_when(asking(SOURCE_PATH).query("id", &room.id), json(&format!("[{held}]")))
        .await?;
    Ok(())
}

/// Has `source`, which holds the one Attribute `named` of `room` in the window, answer Retrieve and Query of it with
/// `attributes`: a request naming another Attribute it answers as one it holds nothing for.
///
/// # Errors
///
/// Returns an error when the source does not serve.
pub async fn answer_alone(source: &ContextSource, room: &Room, named: &str, attributes: &str) -> Result<()> {
    let held = evolution(room, attributes);
    let retrieval = format!("{SOURCE_PATH}/{}", room.id);
    for naming_it in [true, false] {
        let asking = |path: &str| {
            let asked = SourceRequest::new(Method::GET, path).query("timerel", "after");
            if naming_it {
                asked.query_containing("attrs", named)
            } else {
                asked.without_query("attrs")
            }
        };
        source.answer_when(asking(&retrieval), json(&held)).await?;
        source
            .answer_when(asking(SOURCE_PATH).query_containing("id", &room.id), json(&format!("[{held}]")))
            .await?;
    }
    Ok(())
}

/// Requires Retrieve and Query of `room` after `opening` as `groupedValues` avg, naming attrs=speed and aggrGroupBy=zone,
/// to answer the average speed of exactly `zones` and no `zone`.
///
/// # Errors
///
/// Returns the error of a request that cannot be written, sent or answered.
pub async fn expect_zone_averages(broker: &BrokerClient, room: &Room, opening: &str, zones: &[(&str, i64)]) -> Result<()> {
    let grouping = [
        ("timerel", "after"),
        ("timeAt", opening),
        ("attrs", "speed"),
        ("format", "groupedValues"),
        ("aggrMethods", "avg"),
        ("aggrGroupBy", "zone"),
    ];
    for (answer, answered) in room.read(broker, &grouping).await? {
        let averages = format!("{answered}.speed.avg");
        expect_that!(answer.status(), eq(StatusCode::OK), "{} at {answered}", room.id);
        expect_that!(answer.body(), json_absent(&format!("{answered}.zone")), "{} at {answered}", room.id);
        expect_that!(answer.body(), json_count(&averages, zones.len()), "{} at {answered}", room.id);
        for (zone, average) in zones {
            expect_that!(
                answer.body(),
                json_equals(&format!("{averages}['{zone}'][0][0]"), *average),
                "{} at {answered}",
                room.id
            );
        }
    }
    Ok(())
}
