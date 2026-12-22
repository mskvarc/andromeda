//! The refusal of an hourly aggregate a method cannot give, read through Retrieve Temporal Evolution and Query Temporal
//! Evolution of Entities alike: over an Entity one of whose Attributes holds values within one hour that the method cannot
//! combine, or over a requested Attribute of a data type the method is not defined for (clauses 4.5.19, 5.7.3.4 and
//! 5.7.4.4).

use crate::{
    broker::BrokerClient,
    problem::{AnsweredMatcher, problem},
    projected_rooms::hourly,
    shared_averages::AskedAverage,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{EntityId, EntityTypeName, ErrorType, evolution::AggregationMethod},
};

/// Requires Retrieve of the Entity `id`, and Query of every Entity of its type by GET and by POST, asked as `asked` for
/// the hourly `method`, to answer 400 `BadRequestData` with a detail containing each of `named`.
///
/// # Errors
///
/// Returns the error of the instant or of the period, which are both valid.
pub async fn expect_refused(
    broker: &BrokerClient,
    entity: (&EntityId, &EntityTypeName),
    asked: &AskedAverage,
    method: AggregationMethod,
    named: &[&str],
) -> Result<()> {
    let refusal = named.iter().fold(problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData), |refusal, text| {
        refusal.with_detail_containing(text)
    });
    expect_answered(broker, entity, asked, method, &refusal).await
}

/// Requires the reads of [`expect_refused`] to answer 400 `InvalidRequest` with a detail naming `attribute` and `method`:
/// the Attribute is requested, and the method is not defined for its data type.
///
/// # Errors
///
/// Returns the error of the instant or of the period, which are both valid.
pub async fn expect_ineligible(
    broker: &BrokerClient,
    entity: (&EntityId, &EntityTypeName),
    asked: &AskedAverage,
    method: AggregationMethod,
    attribute: &str,
) -> Result<()> {
    let refusal = problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest)
        .with_detail_containing(attribute)
        .with_detail_containing(&method.to_string());
    expect_answered(broker, entity, asked, method, &refusal).await
}

/// Requires Retrieve of the Entity `id`, and Query of every Entity of its type by GET and by POST, asked as `asked` for
/// the hourly `method`, to answer as `refusal` says.
///
/// # Errors
///
/// Returns the error of the instant or of the period, which are both valid.
async fn expect_answered(
    broker: &BrokerClient,
    (id, entity_type): (&EntityId, &EntityTypeName),
    asked: &AskedAverage,
    method: AggregationMethod,
    refusal: &AnsweredMatcher,
) -> Result<()> {
    let reading = broker.with_responses().with_accept(Accept::any());
    let attrs = (!asked.attrs.is_empty()).then(|| asked.attrs.clone());
    let retrieved = reading
        .temporal()
        .retrieve_projected_aggregated(id)
        .selection(hourly(method)?)
        .maybe_pick(asked.lists.pick.clone())
        .maybe_omit(asked.lists.omit.clone())
        .maybe_attrs(attrs.clone())
        .send()
        .await;
    expect_that!(&retrieved, refusal.clone(), "retrieved under {asked:?}");
    for binding in [QueryMethod::Get, QueryMethod::Post] {
        let queried = reading
            .temporal()
            .query_projected_aggregated(hourly(method)?)
            .entity_type(entity_type)
            .maybe_pick(asked.lists.pick.clone())
            .maybe_omit(asked.lists.omit.clone())
            .maybe_attrs(attrs.clone())
            .maybe_split_entities(asked.splitting)
            .method(binding)
            .send()
            .await;
        expect_that!(&queried, refusal.clone(), "queried by {binding:?} under {asked:?}");
    }
    Ok(())
}
