//! Queries answer their Entities after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    identity_matcher::ids_in_order,
    namespace::Namespace,
    paged_buildings::PagedBuildings,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    query::{Locality, q},
};

/// Query Entities over the Buildings with q height>15 and without q, each answering the Buildings it keeps in
/// identifier order: the three of height 20, 30 and 40, then all four.
async fn verify_both_queries(json: &BrokerClient, buildings: &PagedBuildings) -> Result<()> {
    let keyed = json
        .entities()
        .query()
        .entity_type(&buildings.entity_type)
        .q(q::attr("height").gt(15))
        .locality(Locality::Local)
        .send()
        .await?;
    verify_that!(keyed.items(), ids_in_order(&buildings.ids[1..]))?;
    let plain = json
        .entities()
        .query()
        .entity_type(&buildings.entity_type)
        .locality(Locality::Local)
        .send()
        .await?;
    verify_that!(plain.items(), ids_in_order(&buildings.ids))
}

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly, Query Entities with q height>15 and
/// without q answer the Buildings they keep; once the server has ended every session of the tenant's database while
/// they sat idle (at least one), the same two queries answer the same Buildings
/// Clause: 5.7.2
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_qry_ent_9008_queries_answer_their_entities_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let buildings = PagedBuildings::create(&tenant, &namespace).await?;
    let json = tenant.with_accept(Accept::new(NgsiLdMediaType::Json));
    verify_both_queries(&json, &buildings).await?;
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let ended = ServerBackends::of(BrokerRole::Durable)?.terminate(&databases).await?;
    expect_that!(ended, gt(0));
    verify_both_queries(&json, &buildings).await
}
