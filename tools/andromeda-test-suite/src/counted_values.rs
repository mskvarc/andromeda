//! The `distinctCount` and `totalCount` of one Entity's attributes, each written with the instances whose values are told
//! apart (Tables 4.5.19.1-1 to 4.5.19.1-3).
//!
//! The typed model writes no `@json` value object, so the instances and the evolution are written as text, and an answer
//! aggregating a family beside `Property` and `Relationship` is read as JSON.

use crate::{
    body_json::{json_count, json_equals},
    broker::BrokerClient,
    namespace::Namespace,
    raw_temporal,
};
use googletest::prelude::*;
use http::StatusCode;

/// An attribute and how many of its values the broker counts.
#[derive(Debug, Clone, Copy)]
pub struct CountedValues {
    /// The name of the attribute.
    pub name: &'static str,
    /// The JSON objects of its instances, each without an `observedAt`.
    pub instances: &'static [&'static str],
    /// The distinct values among them.
    pub distinct: usize,
}

/// Requires Retrieve as `aggregatedValues` `distinctCount` and `totalCount` of an Entity holding every attribute of
/// `counted`, its instances a minute apart, to count the distinct values of each and all of its instances over the whole
/// range.
///
/// # Errors
///
/// Fails when a name is not valid, an instance is no JSON object or the broker does not answer.
pub async fn expect_counts(broker: &BrokerClient, namespace: &Namespace, counted: &[CountedValues]) -> Result<()> {
    let subject_id = namespace.urn("AggregationSubject", 1)?;
    let subject_type = namespace.entity_type("AggregationSubject")?;
    let attributes = counted
        .iter()
        .map(|values| {
            let instances = values
                .instances
                .iter()
                .enumerate()
                .map(|(minute, instance)| {
                    let members = instance.strip_suffix('}').or_fail()?;
                    Ok(format!(r#"{members}, "observedAt": "2026-11-06T08:{minute:02}:00Z"}}"#))
                })
                .collect::<Result<Vec<_>>>()?
                .join(", ");
            Ok(format!(r#""{}": [{instances}]"#, namespace.attribute(values.name)?))
        })
        .collect::<Result<Vec<_>>>()?
        .join(", ");
    let created = raw_temporal::create(broker, &format!(r#"{{"id": "{subject_id}", "type": "{subject_type}", {attributes}}}"#)).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    let answer = raw_temporal::retrieve(
        broker,
        &subject_id,
        &[
            ("timerel", "after"),
            ("timeAt", "2026-11-06T00:00:00Z"),
            ("format", "aggregatedValues"),
            ("aggrMethods", "distinctCount,totalCount"),
        ],
    )
    .await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    for values in counted {
        let attribute = namespace.attribute(values.name)?;
        for (method, count) in [("distinctCount", values.distinct), ("totalCount", values.instances.len())] {
            let periods = format!("$.{attribute}.{method}");
            expect_that!(answer.body(), json_count(&periods, 1), "{}", values.name);
            expect_that!(
                answer.body(),
                json_equals(&format!("{periods}[0][0]"), i64::try_from(count)?),
                "{}",
                values.name
            );
        }
    }
    Ok(())
}
