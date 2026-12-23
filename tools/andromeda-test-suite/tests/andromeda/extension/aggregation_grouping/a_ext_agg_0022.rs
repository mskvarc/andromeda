//! A value at a path keys its group in the text every read of it answers.

use andromeda_test_suite::{
    broker,
    grouped_averages::expect_averages,
    namespace::Namespace,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// A value in effect, a key into it and the group the key names.
const KEYED: [(&str, &str, &str); 22] = [
    (PLACE, "place[floor]", "3"),
    (PLACE, "place[area]", "1.5"),
    (PLACE, "place[open]", "true"),
    (PLACE, "place[since]", "2026-01-01T00:00:00.500Z"),
    (PLACE, "place[built]", "2026-01-01"),
    (PLACE, "place[opens]", "10:00:00Z"),
    (PLACE, "place[rooms]", "7"),
    (PLACE, "place[owned]", "true"),
    (PLACE, "place[note]", "text"),
    (PLACE, "place[only]", "a"),
    (PLACE, "place[owner.name]", "Ann"),
    (LITERAL, "place[floor]", "3"),
    (LITERAL, "place[note]", "urn:ngsi-ld:null"),
    (LITERAL, "place[owner.name]", "Ann"),
    (JSON, "place[floor]", "3"),
    (JSON, "place[note]", "urn:ngsi-ld:null"),
    (JSON, "place[owner.name]", "Ann"),
    (GEOMETRY, "place[type]", "Point"),
    (GEOMETRY, "place[survey]", "gps"),
    (RELATED, "place.within", "urn:ngsi-ld:Zone:1"),
    (RELATED, "place.within.objectType", "Zone"),
    (RELATED, "place.kind", "hall"),
];

/// A structured value whose members are of every data type.
const PLACE: &str = r#""type": "Property", "value": {"floor": 3, "area": 1.50, "open": true, "only": ["a"], "owner": {"name": "Ann"},
    "since": {"@type": "DateTime", "@value": "2026-01-01T00:00:00.500000Z"}, "built": {"@type": "Date", "@value": "2026-01-01"},
    "opens": {"@type": "Time", "@value": "10:00:00.000Z"}, "note": {"@type": "@json", "@value": "text"},
    "rooms": {"@type": "http://www.w3.org/2001/XMLSchema#integer", "@value": "007"},
    "owned": {"@type": "http://www.w3.org/2001/XMLSchema#boolean", "@value": "1"}}"#;

/// A JSON literal in a Property.
const LITERAL: &str = r#""type": "Property", "value": {"@type": "@json", "@value": {"floor": 3, "note": null, "owner": {"name": "Ann"}}}"#;

/// The same JSON in a `JsonProperty`.
const JSON: &str = r#""type": "JsonProperty", "json": {"floor": 3, "note": null, "owner": {"name": "Ann"}}"#;

/// A geometry with a foreign member.
const GEOMETRY: &str = r#""type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2], "survey": "gps"}"#;

/// A value beside a Relationship and a vocabulary term.
const RELATED: &str = r#""type": "Property", "value": 1, "within": {"type": "Relationship", "object": "urn:ngsi-ld:Zone:1", "objectType": "Zone"},
    "kind": {"type": "VocabProperty", "vocab": "hall"}"#;

/// Pins: a grouped temporal retrieve and query by each key of a table over a Room moving 10 before its place is recorded and
/// 25 on average while it is in effect answer 10 under `@none` and 25 under the text of the value at the path: a number, a
/// Boolean, an instant, a Date, a Time and a String as they are served, a null as `urn:ngsi-ld:null`, a target as its URI
/// and a term as the request context names it
/// Clause: 4.9, 4.5.0, 4.6.3, 4.7, 4.5.20, 4.5.24, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. A key
/// names what every other read answers at the path
#[gtest]
#[tokio::test]
async fn a_ext_agg_0022_a_value_at_a_path_keys_its_group_as_it_is_served() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    for (number, value) in (1..).zip([PLACE, LITERAL, JSON, GEOMETRY, RELATED]) {
        let room = Room::of(&namespace, number)?;
        hold(
            &broker,
            &room,
            &format!(r#"{SPEEDS}, "place": [{{{value}, "observedAt": "2026-11-06T08:00:00Z"}}]"#),
        )
        .await?;
        for (_, key, group) in KEYED.iter().filter(|(held, _, _)| *held == value) {
            expect_averages(&broker, &room, key, &[("@none", 10.0), (group, 25.0)]).await?;
        }
    }
    Ok(())
}
