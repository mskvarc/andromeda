//! The next page of a posted query answers after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    identity_matcher::ids_in_order,
    namespace::Namespace,
    paged_buildings::PagedBuildings,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::NgsiLdMediaType,
    query::Locality,
};

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly holding four Buildings, Query
/// Entities through POST `/entityOperations/query` of their type with limit 2 answers the first two in identifier
/// order; once the server has ended every session of the tenant's database while they sat idle (at least one), its
/// next page answers the other two
/// Clause: 5.7.2, 5.5.9.1, 6.23.3.1
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_qry_pag_9103_the_next_page_of_a_posted_query_answers_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let buildings = PagedBuildings::create(&tenant, &namespace).await?;
    let json = tenant.with_accept(Accept::new(NgsiLdMediaType::Json));
    let first = json
        .entities()
        .query()
        .method(QueryMethod::Post)
        .entity_type(&buildings.entity_type)
        .locality(Locality::Local)
        .limit(2)
        .send()
        .await?;
    expect_that!(first.items(), ids_in_order(&buildings.ids[..2]));
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    expect_that!(ServerBackends::of(BrokerRole::Durable)?.terminate(&databases).await?, gt(0));
    let second = json.send(&first.next_page().or_fail()?).await?;
    expect_that!(second.items(), ids_in_order(&buildings.ids[2..]));
    Ok(())
}
