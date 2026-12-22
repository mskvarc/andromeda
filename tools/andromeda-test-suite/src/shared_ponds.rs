//! The Entity types answered for a Pond several Context Sources hold, read through Retrieve Temporal Evolution and Query
//! Temporal Evolution of Entities alike, and the histories and registrations those reads run over (clauses 4.5.1, 4.16,
//! 5.7.3.4 and 5.7.4.4).

use crate::{
    broker::BrokerClient,
    namespace::Namespace,
    projected_rooms::hourly,
    type_matcher::{Typed, has_type, lists_type, type_count},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        EntityId,
        EntityTypeName,
        Input,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::{temporal_query, type_selection::TypeSelection},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};
use std::fmt::Debug;
use url::Url;

/// The evolution of the Pond `id` of `types`, its `depth` observed `minute` minutes past 08:00.
///
/// # Errors
///
/// Returns the error of the build when a member is not valid.
pub fn depth_at(id: &EntityId, types: &[&EntityTypeName], minute: u32, depth: i64) -> Result<TemporalEntity<Input>> {
    Ok(TemporalEntity::builder()
        .id(id.clone())
        .entity_type(types.iter().map(|name| (*name).clone()).collect::<Vec<_>>())
        .property("depth", Property::builder(depth).observed_at(format!("2026-11-06T08:{minute:02}:00Z").parse()?))
        .build()?)
}

/// The inclusive registration `number` of the Ponds of `namespace` typed `entity_type` at `endpoint`, for both temporal
/// reads.
///
/// # Errors
///
/// Returns the error of the build when a member is not valid.
pub fn ponds_at(namespace: &Namespace, number: u32, entity_type: &EntityTypeName, endpoint: Url) -> Result<CSourceRegistration<Input>> {
    Ok(CSourceRegistration::builder(endpoint)
        .id(namespace.registration_id(number)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(entity_type.clone()).with_id_pattern(namespace.id_pattern("Pond")?)])
            .build()?])
        .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
        .build()?)
}

/// Requires Retrieve and Query of the Pond `id`, the query selecting `selection`, to answer it as `aggregatedValues`
/// with exactly `types`, each once.
///
/// # Errors
///
/// Returns an error when a read is refused or the query answers no Pond.
pub async fn expect_aggregated_types(broker: &BrokerClient, id: &EntityId, selection: &TypeSelection, types: &[&EntityTypeName]) -> Result<()> {
    let reading = broker.with_accept(Accept::any());
    let retrieved = reading
        .temporal()
        .retrieve_aggregated(id)
        .selection(hourly(AggregationMethod::Max)?)
        .send()
        .await?;
    expect_types(retrieved.body(), types, "retrieved aggregated");
    let queried = reading
        .temporal()
        .query_aggregated(hourly(AggregationMethod::Max)?)
        .entity_type(selection.clone())
        .ids([id.clone()])
        .send()
        .await?;
    expect_that!(queried.items(), len(eq(1)));
    expect_types(queried.items().first().or_fail()?, types, "queried aggregated");
    Ok(())
}

/// Requires Retrieve and Query of the Pond `id`, the query selecting `selection`, to answer it normalized with exactly
/// `types`, each once.
///
/// # Errors
///
/// Returns an error when a read is refused or the query answers no Pond.
pub async fn expect_normalized_types(broker: &BrokerClient, id: &EntityId, selection: &TypeSelection, types: &[&EntityTypeName]) -> Result<()> {
    let reading = broker.with_accept(Accept::any());
    let retrieved = reading.temporal().retrieve(id).send().await?;
    expect_types(retrieved.body(), types, "retrieved normalized");
    let queried = reading
        .temporal()
        .query(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
        .entity_type(selection.clone())
        .ids([id.clone()])
        .send()
        .await?;
    expect_that!(queried.items(), len(eq(1)));
    expect_types(queried.items().first().or_fail()?, types, "queried normalized");
    Ok(())
}

/// Requires `pond` to name exactly `types`: a single one written alone, several as an array holding each once (clause
/// 4.5.1).
fn expect_types<R: Typed + Debug>(pond: &R, types: &[&EntityTypeName], read: &str) {
    if let [only] = types {
        expect_that!(pond, has_type(only), "{read}");
        return;
    }
    expect_that!(pond, type_count(types.len()), "{read}");
    for entity_type in types {
        expect_that!(pond, lists_type(entity_type), "{read}");
    }
}
