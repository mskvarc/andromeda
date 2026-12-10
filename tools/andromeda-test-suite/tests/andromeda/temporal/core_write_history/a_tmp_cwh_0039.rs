//! A create observed in a later hour writes its identity row once.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    eventually::{Poll, eventually},
    evolution_matcher::has_evolution,
    namespace::Namespace,
    outcome::Done,
    table_statistics::{TableStatistics, TenantTable},
    tenant_management::database_of,
};
use chrono::{TimeDelta, Utc};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{DateTime, Entity, NgsiLdMediaType, Property},
    query::temporal_query,
};
use std::time::Duration;

/// The Entities the batch creates.
const ENTITIES: u64 = 40;

/// The longest the test waits for the server's statistics to count every identity row the batch inserted: a session
/// reports its counts up to about ten seconds after it falls idle.
const STATISTICS_WAIT: Duration = Duration::from_secs(60);

/// Pins: in a private tenant of a broker recording Core writes in the Temporal Evolution, Batch Entity Create of 40
/// Entities of type `LaterProbe`, each with `temperature` observed at the start of the hour three hours from now,
/// leaves the server's statistics counting the 40 identity rows inserted and no row updated in `entities` or
/// `entity_type_members`, and Query Temporal Evolution of Entities of type `LaterProbe` after two hours from now
/// answers the 40, each with its one `temperature` instance
/// Clause: 4.3.1, 4.5.6, 4.8, 5.6.7, 5.7.4
/// Tenant: private (the subject is the statistics of whole tables of the tenant's database)
/// Recorded: Andromeda deployment, not v1.9.1: clause 4.3.1 leaves it to the broker whether a Core API write updates
/// the Temporal Evolution, and this broker records it in the transaction of the write; the activity horizon a temporal
/// query reads to rule an Evolution out is the broker's own, and a create mints it covering every instant its history
/// records, so its identity row is written once
#[gtest]
#[tokio::test]
async fn a_tmp_cwh_0039_a_create_observed_in_a_later_hour_writes_its_identity_row_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let probe_type = namespace.entity_type("LaterProbe")?;
    let now = Utc::now();
    let observed_at: DateTime = (now + TimeDelta::hours(3)).format("%Y-%m-%dT%H:00:00Z").to_string().parse()?;
    let window_start: DateTime = (now + TimeDelta::hours(2)).format("%Y-%m-%dT%H:%M:%SZ").to_string().parse()?;
    let entities = (0..ENTITIES)
        .map(|number| {
            Ok(Entity::builder()
                .id(namespace.urn("LaterProbe", number)?)
                .entity_type(probe_type.clone())
                .property("temperature", Property::builder(20).observed_at(observed_at))
                .build()?)
        })
        .collect::<Result<Vec<_>>>()?;
    tenant.entities().batch_create(&entities).send().await?.done()?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let statistics = TableStatistics::of(BrokerRole::Durable, &database)?;
    eventually(STATISTICS_WAIT, || async {
        match statistics.changes(TenantTable::Entities).await {
            Ok(changes) if changes.inserted >= ENTITIES => Poll::Ready(()),
            Ok(changes) => Poll::Pending(changes.to_string()),
            Err(error) => Poll::Pending(error.to_string()),
        }
    })
    .await?;
    let identities = statistics.changes(TenantTable::Entities).await?;
    let memberships = statistics.changes(TenantTable::EntityTypeMembers).await?;
    expect_that!(identities.updated, eq(0), "{identities}");
    expect_that!(memberships.updated, eq(0), "{memberships}");
    let page = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::after(window_start))
        .entity_type(&probe_type)
        .limit(100)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(usize::try_from(ENTITIES)?)));
    expect_that!(page.items(), each(has_evolution("temperature", len(eq(1)))));
    Ok(())
}
