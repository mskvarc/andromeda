//! The average speed of a Room per group, however many keys nest the groups, read through Retrieve Temporal Evolution
//! and Query Temporal Evolution of Entities alike.
//!
//! Grouping is an Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
//! `groupedValues` format, and the `temporal_aggregation_grouping` extension adds them.

use crate::{
    body_json::{json_contains_text, json_equals},
    broker::BrokerClient,
    room_readings::{Room, WINDOW},
};
use bytes::Bytes;
use googletest::prelude::*;
use http::{Response, StatusCode};
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value};
use std::collections::BTreeMap;

/// The query of the average speed over the window every Room is read over, grouped by `grouping`.
const fn averages_by(grouping: &str) -> [(&str, &str); 6] {
    let [relation, opening] = WINDOW;
    [
        relation,
        opening,
        ("attrs", "speed"),
        ("format", "groupedValues"),
        ("aggrMethods", "avg"),
        ("aggrGroupBy", grouping),
    ]
}

/// The groups `node` nests below the keys `above`, each as its keys joined by ` / ` beside the aggregate of every period
/// it has, added to `groups`.
fn collect(node: &Value, above: &str, groups: &mut BTreeMap<String, Vec<Option<f64>>>) {
    let Some(below) = node.as_object() else {
        let periods = node.as_array().map_or(&[][..], |periods| periods.as_slice());
        let aggregates = periods.iter().map(|period| period.get(0).and_then(Value::as_f64)).collect();
        groups.insert(above.to_owned(), aggregates);
        return;
    };
    for (key, node) in below {
        let keys = if above.is_empty() { key.to_owned() } else { format!("{above} / {key}") };
        collect(node, &keys, groups);
    }
}

/// The groups the first Entity of `answer` holds the aggregate `method` of its speed of.
fn aggregates(answer: &Response<Bytes>, method: &str) -> Result<BTreeMap<String, Vec<Option<f64>>>> {
    let document: Value = sonic_rs::from_slice(answer.body())?;
    let entity = document.as_array().map_or(Some(&document), |entities| entities.first()).or_fail()?;
    let mut groups = BTreeMap::new();
    collect(entity.get("speed").and_then(|speed| speed.get(method)).or_fail()?, "", &mut groups);
    Ok(groups)
}

/// Requires Retrieve and Query of `room` as `groupedValues` avg, naming attrs=speed and aggrGroupBy=`grouping`, to answer
/// exactly the groups of `expected`: the keys of each, the outermost first and joined by ` / `, beside its average over
/// the one period the window is.
///
/// # Errors
///
/// Returns the error of a request that cannot be written, sent or read.
pub async fn expect_averages(broker: &BrokerClient, room: &Room, grouping: &str, expected: &[(&str, f64)]) -> Result<()> {
    expect_averages_asking(broker, room, &averages_by(grouping), expected).await
}

/// Requires Retrieve and Query of `room` with `parameters`, which ask for the average speed as `groupedValues`, to answer
/// exactly the groups of `expected`, each as [`expect_averages`] names it beside its average over the one period its
/// speeds lie in.
///
/// # Errors
///
/// Returns the error of a request that cannot be written, sent or read.
pub async fn expect_averages_asking(broker: &BrokerClient, room: &Room, parameters: &[(&str, &str)], expected: &[(&str, f64)]) -> Result<()> {
    expect_aggregates(broker, room, parameters, "avg", expected).await
}

/// Requires Retrieve and Query of `room` over the time relation `relation` of `instant`, as `groupedValues` totalCount
/// naming attrs=speed and aggrGroupBy=`grouping`, to answer exactly the groups of `expected`, each beside the number of
/// speeds it has.
///
/// # Errors
///
/// Returns the error of a request that cannot be written, sent or read.
pub async fn expect_counts(broker: &BrokerClient, room: &Room, [relation, instant]: [(&str, &str); 2], grouping: &str, expected: &[(&str, f64)]) -> Result<()> {
    let counting = [
        relation,
        instant,
        ("attrs", "speed"),
        ("format", "groupedValues"),
        ("aggrMethods", "totalCount"),
        ("aggrGroupBy", grouping),
    ];
    expect_aggregates(broker, room, &counting, "totalCount", expected).await
}

/// Requires Retrieve and Query of `room` with `parameters`, which ask for the aggregate `method` of the speed as
/// `groupedValues`, to answer exactly the groups of `expected`, each beside its aggregate over the one period its speeds
/// lie in.
async fn expect_aggregates(broker: &BrokerClient, room: &Room, parameters: &[(&str, &str)], method: &str, expected: &[(&str, f64)]) -> Result<()> {
    let expected: BTreeMap<String, Vec<Option<f64>>> = expected.iter().map(|(keys, aggregate)| ((*keys).to_owned(), vec![Some(*aggregate)])).collect();
    for (answer, answered) in room.read(broker, parameters).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{parameters:?} at {answered}: {:?}", answer.body());
        if answer.status() == StatusCode::OK {
            expect_that!(aggregates(&answer, method)?, eq(&expected), "{parameters:?} at {answered}");
        }
    }
    Ok(())
}

/// Requires the same reads to answer 400 with the NGSI-LD error type `refusal`, naming the key as `named`.
///
/// # Errors
///
/// Returns the error of a request that cannot be written, sent or answered.
pub async fn expect_no_group(broker: &BrokerClient, room: &Room, grouping: &str, (refusal, named): (&str, &str)) -> Result<()> {
    let error_type = format!("https://uri.etsi.org/ngsi-ld/errors/{refusal}");
    for (answer, answered) in room.read(broker, &averages_by(grouping)).await? {
        expect_that!(answer.status(), eq(StatusCode::BAD_REQUEST), "{grouping} at {answered}: {:?}", answer.body());
        expect_that!(answer.body(), json_equals("$.type", error_type.as_str()), "{grouping} at {answered}");
        expect_that!(answer.body(), json_contains_text("$.detail", &format!("'{named}'")), "{grouping} at {answered}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::grouped_averages::aggregates;
    use bytes::Bytes;
    use googletest::prelude::*;
    use http::Response;
    use std::collections::BTreeMap;

    #[gtest]
    fn every_group_is_read_under_the_keys_that_nest_it() -> Result<()> {
        let nested = r#"[{"id":"urn:ngsi-ld:Room:1","speed":{"type":"Property","avg":{"Delft":{"Markt":[[20,"a","b"],[25,"b","c"]],"@none":[]},"@none":{"@none":[[10,"a","b"]]}}}}]"#;
        let groups = aggregates(&Response::new(Bytes::from_static(nested.as_bytes())), "avg")?;
        let expected = [
            ("Delft / Markt", vec![Some(20.0), Some(25.0)]),
            ("Delft / @none", vec![]),
            ("@none / @none", vec![Some(10.0)]),
        ]
        .map(|(keys, averages)| (keys.to_owned(), averages));
        verify_that!(groups, eq(&BTreeMap::from(expected)))
    }
}
