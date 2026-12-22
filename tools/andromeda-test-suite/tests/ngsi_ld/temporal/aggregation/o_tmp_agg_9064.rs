//! The page of an aggregated query that reaches an entity of mixed unit codes is refused.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    outcome::Upserted,
    problem::problem,
    projected_rooms::hourly,
    shared_averages::{mixing_units, temperature_at},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{ErrorType, evolution::AggregationMethod},
};

/// Pins: over three Rooms, the second with a load recorded in two unit codes within the hour, Query as
/// `aggregatedValues` avg with limit 1 answers the first and the third Room each on its page and 400 `BadRequestData`
/// naming load on the page of the second
/// Clause: 5.7.4.4, 4.5.19, 5.5.9, 6.3.10
/// Recorded: clause 5.7.4.4 does not say whether an Entity past the page refuses it; Andromeda aggregates the Entities of
/// the page alone, so a client meets the refusal on the page that reaches the Entity
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9064_the_page_reaching_an_entity_of_mixed_unit_codes_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_type = namespace.entity_type("Room")?;
    for evolution in [
        temperature_at(&namespace.urn("Room", 1)?, &room_type, 0, 20)?,
        mixing_units(&namespace.urn("Room", 2)?, &room_type, 21)?,
        temperature_at(&namespace.urn("Room", 3)?, &room_type, 0, 25)?,
    ] {
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    for (offset, reached) in [(0, 1), (2, 3)] {
        let page = broker
            .with_accept(Accept::any())
            .temporal()
            .query_aggregated(hourly(AggregationMethod::Avg)?)
            .entity_type(&room_type)
            .limit(1)
            .offset(offset)
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "at {offset}");
        expect_that!(page.items().first().or_fail()?.id, eq(&namespace.urn("Room", reached)?), "at {offset}");
    }
    let refused = broker
        .with_responses()
        .with_accept(Accept::any())
        .temporal()
        .query_aggregated(hourly(AggregationMethod::Avg)?)
        .entity_type(&room_type)
        .limit(1)
        .offset(1)
        .send()
        .await;
    expect_that!(
        &refused,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("load")
    );
    Ok(())
}
