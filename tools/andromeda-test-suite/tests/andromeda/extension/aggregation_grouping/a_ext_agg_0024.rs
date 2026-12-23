//! A language range names the one string it selects.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    grouped_averages::{expect_averages, expect_no_group},
    namespace::Namespace,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// Pins: at the `language-ranges` level of `q_target_languages` a grouped temporal retrieve and query over a Room moving 10
/// before its label is recorded and 25 on average while it is north in en, northern in en-GB and noord in nl answer 25 under
/// northern for aggrGroupBy=label[en-GB] and label[*-GB] and under noord for label[nl], and 400 `BadRequestData` naming the key for label[en]
/// and label[en-*], which select two strings
/// Clause: 4.9, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The target
/// language of a key selects languageMap keys as one of `q` does, at that level by the extended filtering of IETF RFC 4647
/// section 3.3.2, under which en selects en-GB too
#[gtest]
#[tokio::test]
async fn a_ext_agg_0024_a_language_range_names_the_one_string_it_selects() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Edge)?;
    let room = Room::of(&namespace, 1)?;
    let labels = r#""label": [{"type": "LanguageProperty", "languageMap": {"en": "north", "en-GB": "northern", "nl": "noord"},
        "observedAt": "2026-11-06T08:00:00Z"}]"#;
    hold(&broker, &room, &format!("{SPEEDS}, {labels}")).await?;
    for (key, group) in [("label[en-GB]", "northern"), ("label[*-GB]", "northern"), ("label[nl]", "noord")] {
        expect_averages(&broker, &room, key, &[("@none", 10.0), (group, 25.0)]).await?;
    }
    for key in ["label[en]", "label[en-*]"] {
        expect_no_group(&broker, &room, key, ("BadRequestData", key)).await?;
    }
    Ok(())
}
