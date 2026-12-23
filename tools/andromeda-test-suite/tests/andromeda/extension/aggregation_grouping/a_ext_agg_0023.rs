//! A path to a value that is not one text, and one the broker reads no value at, name no group.

use andromeda_test_suite::{
    broker,
    grouped_averages::expect_no_group,
    namespace::Namespace,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// Pins: a grouped temporal retrieve and query by a path to an object, to several values, to an empty array, to the
/// coordinates of a geometry, to a language with two strings, to a sub-Attribute holding an object or to an `objectType` of
/// two types answer 400 `BadRequestData` naming the key as it was written, and by a path to an `instanceId`, to a full language
/// tag or to a language range 400 `InvalidRequest` naming it
/// Clause: 4.9, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. A group is
/// the member of a JSON object, so one text names it. No Query Term reads an `instanceId`, and the clause 4.9 grammar spells
/// no tag with a hyphen, which takes the `q_target_languages` extension
#[gtest]
#[tokio::test]
async fn a_ext_agg_0023_a_path_to_no_one_text_names_no_group() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let place = r#""type": "Property", "value": {"owner": {"name": "Ann"}, "names": ["a", "b"], "none": []},
        "site": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}},
        "label": {"type": "LanguageProperty", "languageMap": {"en": ["north", "up"], "en-GB": "northern"}},
        "within": {"type": "Relationship", "object": "urn:ngsi-ld:Zone:1", "objectType": ["Zone", "Area"]},
        "plan": {"type": "Property", "value": {"a": 1}}"#;
    let room = Room::of(&namespace, 1)?;
    hold(
        &broker,
        &room,
        &format!(r#"{SPEEDS}, "place": [{{{place}, "observedAt": "2026-11-06T08:00:00Z"}}]"#),
    )
    .await?;
    for key in [
        "place[owner]",
        "place[names]",
        "place[none]",
        "place.site[coordinates]",
        "place.label[en]",
        "place.plan",
        "place.within.objectType",
    ] {
        expect_no_group(&broker, &room, key, ("BadRequestData", key)).await?;
    }
    expect_no_group(&broker, &room, "place[owner.name],place[names]", ("BadRequestData", "place[names]")).await?;
    for key in ["place.instanceId", "place.site.instanceId", "place.label[en-GB]", "place.label[en-*]"] {
        expect_no_group(&broker, &room, key, ("InvalidRequest", key)).await?;
    }
    Ok(())
}
