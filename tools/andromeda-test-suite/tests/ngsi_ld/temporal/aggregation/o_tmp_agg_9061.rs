//! A query reaching an entity of mixed unit codes is refused as its retrieval is.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    outcome::Upserted,
    projected_rooms::Lists,
    refused_aggregate::expect_refused,
    shared_averages::{AskedAverage, mixing_units, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::model::evolution::AggregationMethod;

/// Pins: over two Rooms, one of them with a load recorded in KGM and then GRM within the hour, Retrieve of that Room and
/// Query of both, by GET and by POST, as `aggregatedValues` avg answer 400 `BadRequestData` naming load, KGM and GRM,
/// without a list, under attrs=load and under pick=id,type,load
/// Clause: 5.7.4.4, 5.7.3.4, 4.5.19, 5.2.5, 5.5.4
/// Recorded: clause 5.7.4.4 raises an error for the request when a requested Attribute is not eligible for a method, and
/// clause 4.5.19 says nothing about instances whose `unitCode` differs; Andromeda converts no units, so it refuses the
/// request rather than leave the Room out of the answer
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9061_a_query_reaching_an_entity_of_mixed_unit_codes_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_type = namespace.entity_type("Room")?;
    let mixed_id = namespace.urn("Room", 2)?;
    for evolution in [
        temperature_at(&namespace.urn("Room", 1)?, &room_type, 0, 20)?,
        mixing_units(&mixed_id, &room_type, 21)?,
    ] {
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    for asked in [
        AskedAverage::default(),
        AskedAverage::naming(vec!["load".parse()?]),
        AskedAverage::under(Lists::picking("id,type,load")?),
    ] {
        expect_refused(&broker, (&mixed_id, &room_type), &asked, AggregationMethod::Avg, &["load", "KGM", "GRM"]).await?;
    }
    Ok(())
}
