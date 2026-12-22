//! A JSON null literal in effect is a group of its own.

use andromeda_test_suite::{
    broker,
    grouped_aggregation::{GroupedAttribute, GroupedEntity, grouped_request},
    grouped_query::{grouped_entities, grouped_query_request},
    namespace::Namespace,
    problem::answered,
    raw_temporal,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: a grouped temporal retrieve and query with aggrGroupBy=zone over a Vehicle driving 10 before its zone is
/// recorded, 20 in north and 30 and 50 while its zone is a JSON literal holding null answer the speed average 10 under
/// `@none`, 20 under north and 40 under `urn:ngsi-ld:null`
/// Clause: 4.5.0, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them, here with at most 3 groups. `@none`
/// keys the instances no value is in effect at, and a null value is keyed by the URI 4.5.0 puts in its place
#[gtest]
#[tokio::test]
async fn a_ext_agg_0011_a_json_null_literal_in_effect_is_a_group_of_its_own() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let evolution = format!(
        r#"{{"id": "{vehicle_id}", "type": "{vehicle_type}",
            "speed": [
                {{"type": "Property", "value": 10, "observedAt": "2024-01-01T07:00:00Z"}},
                {{"type": "Property", "value": 20, "observedAt": "2024-01-01T08:30:00Z"}},
                {{"type": "Property", "value": 30, "observedAt": "2024-01-01T09:30:00Z"}},
                {{"type": "Property", "value": 50, "observedAt": "2024-01-01T09:45:00Z"}}],
            "zone": [
                {{"type": "Property", "value": "north", "observedAt": "2024-01-01T08:00:00Z"}},
                {{"type": "Property", "value": {{"@type": "@json", "@value": null}}, "observedAt": "2024-01-01T09:00:00Z"}}]}}"#
    );
    let created = raw_temporal::create(&broker, &evolution).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    let grouping = "timerel=after&timeAt=1970-01-01T00%3A00%3A00Z&attrs=speed&format=groupedValues&aggrMethods=avg&aggrGroupBy=zone";
    // The client cannot write a parameter of these reads, so they are sent as written.
    let retrieved = broker.send_unchecked(grouped_request(&broker, &vehicle_id, grouping)?).await;
    expect_that!(&retrieved, answered(StatusCode::OK));
    let queried = broker
        .send_unchecked(grouped_query_request(&broker, &format!("type={vehicle_type}&{grouping}"))?)
        .await;
    expect_that!(&queried, answered(StatusCode::OK));
    let mut answers = grouped_entities(queried.as_ref().or_fail()?)?;
    expect_that!(answers, len(eq(1)));
    answers.push(GroupedEntity::read(retrieved.as_ref().or_fail()?)?);
    for grouped in answers {
        let series = grouped.attribute("speed").and_then(GroupedAttribute::single).or_fail()?;
        expect_that!(series.group_keys("avg"), elements_are![eq(&"@none"), eq(&"north"), eq(&"urn:ngsi-ld:null")]);
        for (group, average) in [("@none", 10.0), ("north", 20.0), ("urn:ngsi-ld:null", 40.0)] {
            expect_that!(series.group_value("avg", group), some(eq(average)), "{group}");
        }
    }
    Ok(())
}
