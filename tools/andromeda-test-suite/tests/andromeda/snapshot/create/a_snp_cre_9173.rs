//! A snapshot whose temporal query meets a history that does not read back records the failure.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    damaged_history::damage_instances_holding,
    eventually::retried,
    namespace::Namespace,
    outcome::Upserted,
    shared_averages::temperature_at,
    snapshot_capture::{SnapshotQuery, await_query_problem},
    tenant_management::database_of,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::DateTime,
    query::temporal_query::TemporalQuery,
    snapshot::{QueryDocument, SettledStatus, Snapshot, SnapshotId},
};

/// Pins: a Snapshot whose one temporal query selects two Wells of a private tenant, the stored temperature 21 of the first
/// given a unit code no unit has, settles as failed, its query detail a problem naming that Well
/// Clause: 5.16.1.4, 5.2.42
/// Tenant: private (the subject is a damaged row of the tenant's database)
/// Recorded: Andromeda, not v1.9.1: no clause covers stored data the broker cannot read; a capture without the Well would not
/// be the result of the query
#[gtest]
#[tokio::test]
async fn a_snp_cre_9173_a_snapshot_whose_temporal_query_meets_an_unreadable_history_records_the_failure() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let well_type = namespace.entity_type("Well")?;
    let damaged_id = namespace.urn("Well", 1)?;
    for (id, temperature) in [(&damaged_id, 21), (&namespace.urn("Well", 2)?, 22)] {
        tenant
            .temporal()
            .create_or_update(&temperature_at(id, &well_type, 0, temperature)?)
            .send()
            .await?
            .created()?;
    }
    let database = database_of(&durable, &namespace.tenant()?).await?;
    // A recorded instance reaches the history table after the write is answered.
    retried(async || Ok(damage_instances_holding(BrokerRole::Durable, &database, 21).await?)).await?;
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .temporal_query(
            QueryDocument::temporal_builder(TemporalQuery::after("2026-11-06T00:00:00Z".parse::<DateTime>()?))
                .entities([well_type.as_str()])
                .build()?,
        )
        .build()?;
    tenant.snapshots().create(&snapshot).send().await?;
    let problem = await_query_problem(&tenant, &snapshot_id, SettledStatus::Failure, SnapshotQuery::Temporal(0)).await?;
    expect_that!(problem.detail, some(contains_substring(damaged_id.to_string())));
    Ok(())
}
