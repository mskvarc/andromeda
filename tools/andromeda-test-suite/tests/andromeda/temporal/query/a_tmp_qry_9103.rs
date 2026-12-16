//! Temporal queries over Entities whose names the broker no longer holds in memory answer on a tenant of one
//! connection, whole and cut by lastN.

use andromeda_test_suite::{broker, broker_role::BrokerRole, identity_matcher::has_id, namespace::Namespace, outcome::Upserted, paged_history::stamp};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{EntityId, EntityTypeName, NgsiLdMediaType, Property, evolution::TemporalEntity},
    query::temporal_query,
};
use std::time::{Duration, Instant};
use tokio::time::sleep;

/// Twice the forgetful broker's `database.name_cache.idle_eviction_after`, so every name the Entities hold has gone
/// unused long enough to be forgotten.
const NAMES_FORGOTTEN: Duration = Duration::from_secs(4);

/// The longest a query may take: a read that waited for its own connection would wait out the acquire deadline.
const ANSWERED_WITHIN: Duration = Duration::from_secs(1);

/// Create the Entities `<kind>:1` to `<kind>:3` of the type `kind`, each holding `attribute` observed at the first
/// `instances` minutes of 2024-01-01, and answer their identifiers.
async fn three_histories(
    broker: &broker::BrokerClient,
    namespace: &Namespace,
    kind: &str,
    attribute: &str,
    instances: u32,
) -> Result<(EntityTypeName, Vec<EntityId>)> {
    let entity_type = namespace.entity_type(kind)?;
    let mut ids = Vec::new();
    for n in 1..=3 {
        let id = namespace.urn(kind, n)?;
        let entity = (0..instances)
            .try_fold(
                TemporalEntity::builder().id(id.clone()).entity_type(entity_type.clone()),
                |builder, minute| -> Result<_> { Ok(builder.property(attribute, Property::builder(minute).observed_at(stamp(minute)?))) },
            )?
            .build()?;
        broker.temporal().create_or_update(&entity).send().await?.created()?;
        ids.push(id);
    }
    Ok((entity_type, ids))
}

/// Pins: on a broker forgetting a dictionary name unused for two seconds, serving the default tenant's requests on one
/// connection and answering two temporal instances per attribute, Query Temporal Evolution of Entities before
/// 2024-01-01T01:40:00Z by type over three Vehicles each holding two `speed` instances, sent four seconds after they were
/// created, answers 200 within one second with the three Vehicles; the same query with `lastN` 3 over three Trams each
/// holding three `fuel` instances, whose names went unused as long, answers 206 within one second with the three Trams
/// Clause: 5.7.4, 6.3.10
/// Recorded: Andromeda configuration, not v1.9.1: the forgetful broker forgets a dictionary name unused for two seconds
/// (`database.name_cache.idle_eviction_after`), opens one request connection for the default tenant
/// (`tenancy.default_tenant.max_connections`) and answers at most two instances per attribute
/// (`temporal.query.max_last_n`), so a `lastN` of 3 is read backwards over one snapshot and cut, and each read meets
/// keys whose names it reads from the dictionary through the pool whose one connection the read takes
#[gtest]
#[tokio::test]
async fn a_tmp_qry_9103_temporal_queries_over_entities_whose_names_were_forgotten_answer_on_a_tenant_of_one_connection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Forgetful)?;
    let (vehicle_type, vehicle_ids) = three_histories(&broker, &namespace, "Vehicle", "speed", 2).await?;
    let (tram_type, tram_ids) = three_histories(&broker, &namespace, "Tram", "fuel", 3).await?;
    sleep(NAMES_FORGOTTEN).await;
    let json = broker.with_heads().with_accept(Accept::new(NgsiLdMediaType::Json));

    let sent = Instant::now();
    let whole = json
        .temporal()
        .query(temporal_query::before(stamp(100)?))
        .entity_type(&vehicle_type)
        .send()
        .await?;
    expect_that!(sent.elapsed(), le(ANSWERED_WITHIN));
    expect_that!(whole.status, eq(StatusCode::OK));
    expect_that!(
        whole.outcome.items(),
        unordered_elements_are![has_id(&vehicle_ids[0]), has_id(&vehicle_ids[1]), has_id(&vehicle_ids[2])]
    );

    let sent = Instant::now();
    let cut = json
        .temporal()
        .query(temporal_query::before(stamp(100)?).last_n(3))
        .entity_type(&tram_type)
        .send()
        .await?;
    expect_that!(sent.elapsed(), le(ANSWERED_WITHIN));
    expect_that!(cut.status, eq(StatusCode::PARTIAL_CONTENT));
    expect_that!(
        cut.outcome.items(),
        unordered_elements_are![has_id(&tram_ids[0]), has_id(&tram_ids[1]), has_id(&tram_ids[2])]
    );
    Ok(())
}
