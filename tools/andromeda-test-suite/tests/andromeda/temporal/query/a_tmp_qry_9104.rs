//! A temporal query names the entity whose stored history does not read back, and answers the others.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    damaged_history::damage_instances_holding,
    eventually::retried,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Upserted,
    projected_rooms::hourly,
    shared_averages::temperature_at,
    tenant_management::database_of,
};
use googletest::prelude::*;
use http::HeaderMap;
use ngsi_ld::{
    http::{
        ResponseHead,
        headers::{Accept, NgsiLdWarnings, WarningCode},
    },
    model::{EntityId, evolution::AggregationMethod},
    query::temporal_query,
};

/// Requires `headers` to carry one `NGSILD-Warning`, of code 299 and naming `id`.
fn expect_named(headers: &HeaderMap, id: &EntityId) -> Result<()> {
    let warnings = ResponseHead::new(headers.clone()).typed::<NgsiLdWarnings>().into_valid().or_fail()?;
    let named: Vec<(WarningCode, String)> = warnings.iter().map(|warning| (warning.code(), warning.text().to_string())).collect();
    expect_that!(
        named,
        elements_are![(eq(&WarningCode::MiscellaneousPersistentWarning), contains_substring(id.to_string()))]
    );
    Ok(())
}

/// Pins: over two Wells of a private tenant, the stored temperature 21 of the first given a unit code no unit has, Query
/// Temporal Evolution of Entities, normalized and as `aggregatedValues` avg, answers 200 with the second alone and one
/// `NGSILD-Warning` of code 299 naming the first
/// Clause: 5.7.4, 6.3.17
/// Tenant: private (the subject is a damaged row of the tenant's database)
/// Recorded: Andromeda, not v1.9.1: no clause covers stored data the broker cannot read; clause 6.3.17 gives the header the
/// role of telling a client that data is missing
#[gtest]
#[tokio::test]
async fn a_tmp_qry_9104_a_temporal_query_names_the_entity_whose_history_does_not_read_back() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let well_type = namespace.entity_type("Well")?;
    let (damaged_id, sound_id) = (namespace.urn("Well", 1)?, namespace.urn("Well", 2)?);
    for (id, temperature) in [(&damaged_id, 21), (&sound_id, 22)] {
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
    let reading = tenant.with_heads().with_accept(Accept::any());
    let normalized = reading
        .temporal()
        .query(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
        .entity_type(&well_type)
        .send()
        .await?;
    expect_that!(normalized.outcome.items(), elements_are![has_id(&sound_id)]);
    expect_named(normalized.head.headers(), &damaged_id)?;
    let aggregated = reading
        .temporal()
        .query_aggregated(hourly(AggregationMethod::Avg)?)
        .entity_type(&well_type)
        .send()
        .await?;
    expect_that!(aggregated.outcome.items(), len(eq(1)));
    expect_that!(aggregated.outcome.items().first().or_fail()?.id, eq(&sound_id));
    expect_named(aggregated.head.headers(), &damaged_id)
}
