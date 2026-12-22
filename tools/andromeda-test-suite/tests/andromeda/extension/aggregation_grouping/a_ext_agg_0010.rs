//! A group a method obtains no value in holds no period.

use andromeda_test_suite::{
    broker,
    grouped_aggregation::{GroupedAttribute, GroupedEntity, grouped_request},
    namespace::Namespace,
    outcome::Upserted,
    problem::answered,
};
use cefact_units::UnitCode;
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{Property, evolution::TemporalEntity};

/// Pins: a grouped temporal retrieve with stddev and `totalCount` by unitCode over one load in KGM and two in GRM answers
/// 200 with the groups GRM and KGM under both methods, the KGM group of stddev holding no period
/// Clause: 4.5.0, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them, here with at most 3 groups. Every
/// method of an attribute names the same groups, and one a method obtains no value in holds an empty array, since 4.5.0
/// rules out null
#[gtest]
#[tokio::test]
async fn a_ext_agg_0010_a_group_a_method_obtains_no_value_in_holds_no_period() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let load = |value: i64, unit: UnitCode, observed: &str| -> Result<_> { Ok(Property::builder(value).unit_code(unit).observed_at(observed.parse()?)) };
    let vehicle_evolution = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .property("load", load(3, UnitCode::Kgm, "2024-01-01T08:00:00Z")?)
        .property("load", load(5, UnitCode::Grm, "2024-01-01T08:10:00Z")?)
        .property("load", load(7, UnitCode::Grm, "2024-01-01T08:20:00Z")?)
        .build()?;
    broker.temporal().create_or_update(&vehicle_evolution).send().await?.created()?;
    // The client cannot write a parameter of this read, so it is sent as written.
    let request = grouped_request(
        &broker,
        &vehicle_id,
        "timerel=after&timeAt=1970-01-01T00%3A00%3A00Z&attrs=load&format=groupedValues&aggrMethods=stddev,totalCount&aggrGroupBy=unitCode",
    )?;
    let answer = broker.send_unchecked(request).await;
    expect_that!(&answer, answered(StatusCode::OK));
    let grouped = GroupedEntity::read(answer.as_ref().or_fail()?)?;
    let series = grouped.attribute("load").and_then(GroupedAttribute::single).or_fail()?;
    for method in ["stddev", "totalCount"] {
        expect_that!(series.group_keys(method), elements_are![eq(&"GRM"), eq(&"KGM")], "{method}");
    }
    expect_that!(series.group_value("stddev", "GRM"), some(all!(gt(1.41), lt(1.42))));
    expect_that!(series.group_value("stddev", "KGM"), none());
    expect_that!(series.group_value("totalCount", "KGM"), some(eq(1.0)));
    Ok(())
}
