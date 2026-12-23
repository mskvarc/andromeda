//! A bracketed language names a string of a languageMap, and a member of any other value.

use andromeda_test_suite::{
    broker,
    grouped_averages::expect_averages,
    namespace::Namespace,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// Pins: a grouped temporal retrieve and query over a Room moving 10 before its label is recorded, 20 while its label is the
/// `LanguageProperty` north in en and noord in NL and 30 while it is a Property with the member en answer for
/// aggrGroupBy=label[en] the average 10 under `@none` and 25 under north, for label[nl] 20 under noord and 20 under `@none`,
/// and for label[fr] 20 under `@none` alone
/// Clause: 4.9, 4.5.18, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The family
/// of the value in effect decides what a group names, and a language tag is compared ignoring case (IETF RFC 5646 section
/// 2.1.1)
#[gtest]
#[tokio::test]
async fn a_ext_agg_0019_a_bracketed_language_names_a_string_of_a_language_map() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let labels = r#""label": [
        {"type": "LanguageProperty", "languageMap": {"en": "north", "NL": "noord"}, "observedAt": "2026-11-06T08:00:00Z"},
        {"type": "Property", "value": {"en": "north"}, "observedAt": "2026-11-06T10:00:00Z"}]"#;
    hold(&broker, &room, &format!("{SPEEDS}, {labels}")).await?;
    expect_averages(&broker, &room, "label[en]", &[("@none", 10.0), ("north", 25.0)]).await?;
    expect_averages(&broker, &room, "label[nl]", &[("@none", 20.0), ("noord", 20.0)]).await?;
    expect_averages(&broker, &room, "label[fr]", &[("@none", 20.0)]).await
}
