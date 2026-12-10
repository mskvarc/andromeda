//! A page refused for its size leaves no statement running and the pool answering.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    eventually::{Poll, eventually},
    namespace::Namespace,
    problem::problem,
    server_backends::{BackendScope, ServerBackends},
    tenant_management::databases_of,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, ErrorType, NgsiLdMediaType},
};
use std::time::Duration;

/// Entities the collection holds: eighty Entities of about 935 kB render to about 75 MB, past the 64 MiB ceiling.
const ENTITIES: u32 = 80;

/// Entities a page under the ceiling carries.
const FITTING: u32 = 8;

/// Bytes of text in the one Property of each Entity, under the 1,000,000 an entity may hold.
const BLOB_BYTES: usize = 935_000;

/// The text of the statement that reads the Entities of a page's heads.
const PAGE_ROWS_STATEMENT: &str = "WITH ORDINALITY AS k(key, position)";

/// How long the server may take to end the statement of a refused page.
const STOPPED_WITHIN: Duration = Duration::from_secs(5);

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly holding eighty Entities of 935,000
/// bytes each, Query Entities with limit 80 answers 403 `TooManyResults`, within 5 s no backend of the tenant's
/// database still runs the statement reading the page's Entities, and the same query with limit 8 then answers 200
/// with 8 Entities
/// Clause: 5.5.6, 5.7.2
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a page is read one Entity at a time while it is written, and a page
/// refused at its byte ceiling closes the connection its read held, so the server stops sending the rest of the page
#[gtest]
#[tokio::test]
async fn a_lim_pgp_9013_a_refused_page_leaves_no_statement_running_and_the_pool_answering() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let blob_type = namespace.entity_type("Blob")?;
    for index in 0..ENTITIES {
        let entity = Entity::builder()
            .id(namespace.urn("Blob", format!("{index:04}"))?)
            .entity_type(blob_type.clone())
            .property("blob", "x".repeat(BLOB_BYTES))
            .build()?;
        tenant.entities().create(&entity).send().await?;
    }
    let over = tenant
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&blob_type)
        .limit(ENTITIES)
        .send()
        .await;
    expect_that!(&over, problem(StatusCode::FORBIDDEN, ErrorType::TooManyResults));
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let database = databases.into_iter().next().or_fail()?;
    let server = ServerBackends::of(BrokerRole::Durable)?;
    let scope = BackendScope::RunningStatement {
        database,
        fragment: PAGE_ROWS_STATEMENT,
    };
    eventually(STOPPED_WITHIN, || async {
        match server.count(&scope).await {
            Ok(0) => Poll::Ready(()),
            Ok(running) => Poll::Pending(format!("{running} backends still run the page's statement")),
            Err(error) => Poll::Pending(format!("the server could not be read: {error}")),
        }
    })
    .await?;
    let under = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&blob_type)
        .limit(FITTING)
        .send()
        .await?;
    expect_that!(under.status(), eq(StatusCode::OK));
    expect_that!(under.items(), len(eq(usize::try_from(FITTING)?)));
    Ok(())
}
