//! A pick naming an attribute a method does not apply to is refused as attrs naming it is.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    outcome::Upserted,
    problem::problem,
    projected_rooms::{Lists, hourly, room},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{ErrorType, NgsiLdMediaType, evolution::AggregationMethod},
};

/// Pins: avg under pick=id,type,name over a Room whose name is a String, and max under a pick of `id`, `type` and an
/// attribute nothing recorded, answer 400 `InvalidRequest` on Retrieve Temporal Evolution and on Query Temporal
/// Evolution of Entities by GET and by POST, as attrs naming the attribute does
/// Clause: 5.7.4.4, 4.21, Table 4.5.19.1-1, Table 6.18.3.2-1, Table 6.19.3.1-1
/// Recorded: 5.7.4.4 refuses a query one of whose requested Attributes is not eligible for a method, and the tables
/// make attrs a synonym for pick; 5.7.3.4 states no such refusal and no clause says what an attribute without a value
/// is eligible for. Andromeda refuses both operations alike, and admits an attribute never recorded to the counting
/// methods only
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9055_a_pick_of_an_ineligible_attribute_is_refused_as_attrs_is() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let evolution = room(&room_id, &room_type, 21, 40)?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    let unrecorded = namespace.attribute("unknown")?;
    let refusing = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    let refused = || problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest);
    for (method, attribute) in [(AggregationMethod::Avg, "name"), (AggregationMethod::Max, unrecorded.as_ref())] {
        let lists = Lists::picking(&format!("id,type,{attribute}"))?;
        let retrieved = refusing
            .temporal()
            .retrieve_projected_aggregated(&room_id)
            .selection(hourly(method)?)
            .maybe_pick(lists.pick.clone())
            .send()
            .await;
        expect_that!(&retrieved, refused(), "of {attribute}");
        let named = refusing
            .temporal()
            .retrieve_aggregated(&room_id)
            .selection(hourly(method)?)
            .attrs(vec![attribute])
            .send()
            .await;
        expect_that!(&named, refused(), "of {attribute}");
        for binding in [QueryMethod::Get, QueryMethod::Post] {
            let queried = refusing
                .temporal()
                .query_projected_aggregated(hourly(method)?)
                .entity_type(&room_type)
                .maybe_pick(lists.pick.clone())
                .method(binding)
                .send()
                .await;
            expect_that!(&queried, refused(), "of {attribute} by {binding:?}");
        }
    }
    Ok(())
}
