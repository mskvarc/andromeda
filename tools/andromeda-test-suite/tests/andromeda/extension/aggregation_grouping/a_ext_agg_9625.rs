//! Grouping by the type gives one group named as the Entity's own type is.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
    typed_groups::{NEAR, expect_counts_by_type, expect_no_type_group},
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: over a Room with three values of the Property `speed` and one of the Relationship `near`, Retrieve and Query as
/// `groupedValues` totalCount by type answer 3 and 1, each under the one group the `type` of the answer names. A Room
/// of two Entity Types answers 400 `BadRequestData` naming `type`
/// Clause: 4.5.1, 4.16, 4.5.19, 5.7.3.4, 5.7.4.4, 5.5.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. `type` is the member of the Entity, not
/// of its Attributes, and a list names no group
#[gtest]
#[tokio::test]
async fn a_ext_agg_9625_grouping_by_type_gives_the_one_group_of_the_entity_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    hold(&broker, &room, &format!("{SPEEDS}, {NEAR}")).await?;
    expect_counts_by_type(&broker, &room, &[("speed", 3), ("near", 1)]).await?;
    let of_two_types = Room::of(&namespace, 2)?;
    let studio = namespace.entity_type("Studio")?;
    let body = format!(
        r#"{{"id": "{}", "type": ["{}", "{studio}"], {SPEEDS}}}"#,
        of_two_types.id, of_two_types.entity_type
    );
    let created = raw_temporal::create(&broker, &body).await?;
    verify_that!(created.status(), eq(StatusCode::CREATED))?;
    expect_no_type_group(&broker, &of_two_types).await
}
