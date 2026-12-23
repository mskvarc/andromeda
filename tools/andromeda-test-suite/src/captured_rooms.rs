//! A Snapshot of queries over Rooms, and the numbers it holds of one Attribute, read as the ones a live query
//! answers are, for a test whose subject is which instances a Snapshot stored (clauses 5.7.4.4 and 5.16.1.4).

use crate::{
    attribute_reading::value_of,
    broker::{BrokerClient, SuiteTransport},
    evolution_matcher::instances,
    namespace::Namespace,
    snapshot_capture::await_status,
};
use googletest::prelude::*;
use ngsi_ld::{
    client::Temporal,
    model::{EntityId, EntityTypeName, Input, Output, Value, evolution::TemporalEntity},
    query::temporal_query::TemporalQuery,
    snapshot::{QueryDocument, SettledStatus, Snapshot, SnapshotId, SnapshotStatus, TemporalEvolutionQuery},
};

/// A Room an answer holds, with the value of every instance of the Attribute read, in the answer's order.
pub type RoomValues = (EntityId, Vec<i64>);

/// Creates the Snapshot 1 of `namespace` with the temporal `queries` at `broker`, and waits until it settles as a
/// success.
///
/// # Errors
///
/// Returns the failure of creating it, or of the last read when it never settles so.
pub async fn capture(
    broker: &BrokerClient,
    namespace: &Namespace,
    queries: impl IntoIterator<Item = QueryDocument<TemporalEvolutionQuery>>,
) -> Result<SnapshotId> {
    let id = snapshot_id(namespace)?;
    let snapshot = Snapshot::builder().id(id.clone()).temporal_queries(queries).build()?;
    settle(broker, id, &snapshot, SettledStatus::Success).await
}

/// Creates the Snapshot 1 of `namespace` with the temporal `queries` at `broker`, and waits until it settles holding no
/// Entity (clause 5.2.41).
///
/// # Errors
///
/// Returns the failure of creating it, or of the last read when it never settles so.
pub async fn capture_nothing(
    broker: &BrokerClient,
    namespace: &Namespace,
    queries: impl IntoIterator<Item = QueryDocument<TemporalEvolutionQuery>>,
) -> Result<SnapshotId> {
    let id = snapshot_id(namespace)?;
    let snapshot = Snapshot::builder().id(id.clone()).temporal_queries(queries).build()?;
    settle(broker, id, &snapshot, SettledStatus::Empty).await
}

/// Creates the Snapshot 1 of `namespace` with the entity `queries` at `broker`, and waits until it settles as a success.
///
/// # Errors
///
/// Returns the failure of creating it, or of the last read when it never settles so.
pub async fn capture_current(broker: &BrokerClient, namespace: &Namespace, queries: impl IntoIterator<Item = QueryDocument>) -> Result<SnapshotId> {
    let id = snapshot_id(namespace)?;
    let snapshot = Snapshot::builder().id(id.clone()).queries(queries).build()?;
    settle(broker, id, &snapshot, SettledStatus::Success).await
}

/// The identifier of the Snapshot 1 of `namespace`.
fn snapshot_id(namespace: &Namespace) -> Result<SnapshotId> {
    Ok(format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse()?)
}

/// Creates `snapshot`, named `id`, at `broker`, and waits until it settles as `settled`.
async fn settle(broker: &BrokerClient, id: SnapshotId, snapshot: &Snapshot<Input>, settled: SettledStatus) -> Result<SnapshotId> {
    broker.snapshots().create(snapshot).send().await?;
    await_status(broker, &id, SnapshotStatus::Settled(settled)).await?;
    Ok(id)
}

/// The numbers `attribute` holds of every Room of the type `rooms` that `temporal` answers `query` with, none for a Room
/// without it.
///
/// # Errors
///
/// Returns the error of the broker, and a failure when an instance holds no whole number.
pub async fn values(temporal: Temporal<'_, SuiteTransport>, rooms: &EntityTypeName, attribute: &str, query: TemporalQuery) -> Result<Vec<RoomValues>> {
    let page = temporal.query(query).entity_type(rooms).send().await?;
    values_of(page.items(), attribute)
}

/// The numbers `attribute` holds of every Room of `rooms`, those an answer holds, none for a Room without it.
///
/// # Errors
///
/// Returns a failure when an instance holds no whole number.
pub fn values_of(rooms: &[TemporalEntity<Output>], attribute: &str) -> Result<Vec<RoomValues>> {
    rooms
        .iter()
        .map(|room| {
            let held = instances(room, attribute).unwrap_or_default();
            let values = held.iter().map(|instance| {
                let Some(Value::Number(number)) = &value_of(instance) else {
                    return None.or_fail();
                };
                number.as_i64().or_fail()
            });
            Ok((room.id.clone(), values.collect::<Result<Vec<i64>>>()?))
        })
        .collect()
}
