//! A String older than the last n instances refuses no aggregation of them.

use andromeda_test_suite::{
    broker,
    last_n_averages::{expect_last_average, levels},
    namespace::Namespace,
    outcome::Upserted,
};
use googletest::prelude::*;
use ngsi_ld::model::Value;

/// Pins: over a Sensor whose level is a String at 07:00, 5 at 08:00 and 7 at 09:00, Retrieve and Query by GET and by POST as
/// `aggregatedValues` avg with attrs=level answer 7 under `lastN` 1 and 6 under `lastN` 2, and refuse with 400
/// `InvalidRequest` under `lastN` 3, whose instances hold the String
/// Clause: 5.7.3.4, 5.7.4.4, Table 4.5.19.1-1
/// Recorded: clause 5.7.4.4 raises `InvalidRequest` when a requested Attribute is not eligible right after limiting the
/// representation to the Attribute instances up to `lastN`, and does not say whether an older instance counts; Andromeda
/// judges eligibility over the instances the representation aggregates
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9072_a_string_older_than_the_last_n_instances_refuses_no_average_of_them() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sensor_id = namespace.urn("Sensor", 1)?;
    let sensor_type = namespace.entity_type("Sensor")?;
    let evolution = levels(
        &sensor_id,
        &sensor_type,
        vec![(Value::from("unknown"), 7), (Value::from(5), 8), (Value::from(7), 9)],
    )?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    for (last_n, average) in [(1, Some(7)), (2, Some(6)), (3, None)] {
        expect_last_average(&broker, (&sensor_id, &sensor_type), last_n, average).await?;
    }
    Ok(())
}
