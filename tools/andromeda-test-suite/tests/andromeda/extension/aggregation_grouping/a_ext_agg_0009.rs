//! A grouped aggregation groups by an attribute its pick leaves out.

use andromeda_test_suite::{
    broker,
    grouped_aggregation::{GroupedAttribute, GroupedEntity, grouped_request},
    namespace::Namespace,
    outcome::Upserted,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{Property, evolution::TemporalEntity};

/// Pins: a grouped temporal retrieve with aggrGroupBy=zone answers under pick=id,type,speed the speed averages per zone
/// that attrs=speed answers, 10 in north and 30 in south, and no member zone
/// Clause: 4.5.19, 5.7.3.5, 4.21, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them, here with at most 3 groups
#[gtest]
#[tokio::test]
async fn a_ext_agg_0009_a_grouped_aggregation_groups_by_an_attribute_its_pick_leaves_out() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let evolution = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .property("speed", Property::builder(10).observed_at("2024-01-01T08:00:00Z".parse()?))
        .property("speed", Property::builder(30).observed_at("2024-03-01T08:00:00Z".parse()?))
        .property("zone", Property::builder("north").observed_at("2024-01-01T00:00:00Z".parse()?))
        .property("zone", Property::builder("south").observed_at("2024-02-01T00:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    for list in ["attrs=speed", "pick=id,type,speed"] {
        // The client cannot write a parameter of this read, so it is sent as written.
        let request = grouped_request(
            &broker,
            &vehicle_id,
            &format!("timerel=after&timeAt=1970-01-01T00%3A00%3A00Z&{list}&format=groupedValues&aggrMethods=avg&aggrGroupBy=zone"),
        )?;
        let answer = broker.send_unchecked(request).await;
        expect_that!(&answer, answered(StatusCode::OK));
        let grouped = GroupedEntity::read(answer.as_ref().or_fail()?)?;
        let series = grouped.attribute("speed").and_then(GroupedAttribute::single).or_fail()?;
        expect_that!(series.group_value("avg", "north"), some(eq(10.0)), "under {list}");
        expect_that!(series.group_value("avg", "south"), some(eq(30.0)), "under {list}");
        expect_that!(series.group_count("avg"), eq(2), "under {list}");
        expect_that!(grouped.attribute("zone"), none(), "under {list}");
    }
    Ok(())
}
