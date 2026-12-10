//! A temporal query page reads the history of its Entities in a fixed number of statements, whatever the Entities it
//! holds.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    eventually::{Poll, delivery_deadline, eventually},
    namespace::Namespace,
    outcome::Done,
    statement_statistics::{StatementCalls, StatementStatistics},
    tenant_management::database_of,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Property},
    query::{scope_query::ScopeQuery, temporal_query},
};

/// The Entities the batch creates.
const ENTITIES: u32 = 30;

/// The name every statement reading the history of a page of Entities gives each row's Entity.
const READ_ENTITY_ID: &str = "read_entity_id";

/// The statements that read a page without `lastN`, whose streams a common cut may end: the edge of every stream, its
/// Instances and its Scope, each one statement over every Entity of the page.
const STATEMENTS_PER_CUT_PAGE: u64 = 3;

/// The statements that read a page with a `lastN` it answers whole: its Instances and its Scope, each one statement
/// over every Entity of the page.
const STATEMENTS_PER_LAST_N_PAGE: u64 = 2;

/// The calls of the statements reading a page once `total` of them ran, as the server counts them.
async fn calls_after(statistics: &StatementStatistics, total: u64) -> Result<StatementCalls> {
    Ok(eventually(delivery_deadline(), || async {
        match statistics.calls_containing(READ_ENTITY_ID).await {
            Ok(calls) if calls.total() == total => Poll::Ready(calls),
            Ok(calls) => Poll::Pending(format!("{} calls, {total} awaited", calls.total())),
            Err(error) => Poll::Pending(error.to_string()),
        }
    })
    .await?)
}

/// Pins: in a private tenant of a broker recording Core writes in the Temporal Evolution holding 30 Entities of type
/// `PageBin`, each with one `fillLevel` instance observed in 2026 and half of them in scope `/cityA`, Query Temporal
/// Evolution of Entities after 2026-01-01 with `limit` 3, with `limit` 30, and with `limit` 30 and `scopeQ=/cityA`
/// each runs 3 statements reading the history of its Entities, always the same three statement shapes, and with
/// `lastN` 1 and `limit` 30, which answers each Entity as its history arrives, 2 more
/// Clause: 4.18, 5.7.4, 6.3.10
/// Tenant: private (the statement counts of the server are those of a whole database)
/// Recorded: Andromeda implementation, not v1.9.1: a page reads the instances and the Scope of all its Entities in one
/// statement each, and a page without `lastN` first reads the edge of every stream of them in one more, which settles
/// the common cut of clause 6.3.10, each with the identifiers bound as one array, so the statements a page runs and
/// their shapes do not grow with its size
#[gtest]
#[tokio::test]
async fn a_tmp_qry_9101_a_temporal_query_page_reads_its_history_in_a_fixed_number_of_statements_whatever_its_entity_count() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let bin_type = namespace.entity_type("PageBin")?;
    let entities = (0..ENTITIES)
        .map(|number| {
            let city = if number % 2 == 0 { "cityA" } else { "cityB" };
            Ok(Entity::builder()
                .id(namespace.urn("PageBin", number)?)
                .entity_type(bin_type.clone())
                .scope(format!("/{namespace}/{city}").as_str())
                .property("fillLevel", Property::builder(number).observed_at("2026-06-01T00:00:00Z".parse()?))
                .build()?)
        })
        .collect::<Result<Vec<_>>>()?;
    tenant.entities().batch_create(&entities).send().await?.done()?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let statistics = StatementStatistics::of(BrokerRole::Durable, &database)?;
    statistics.enable().await?;
    expect_that!(statistics.calls_containing(READ_ENTITY_ID).await?.total(), eq(0));
    let json = tenant.with_accept(Accept::new(NgsiLdMediaType::Json));

    let page = json
        .temporal()
        .query(temporal_query::after("2026-01-01T00:00:00Z".parse()?))
        .entity_type(&bin_type)
        .limit(3)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(3)));
    let small = calls_after(&statistics, STATEMENTS_PER_CUT_PAGE).await?;
    expect_that!(small.counts(), each(eq(&1)));

    let page = json
        .temporal()
        .query(temporal_query::after("2026-01-01T00:00:00Z".parse()?))
        .entity_type(&bin_type)
        .limit(30)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(30)));
    let large = calls_after(&statistics, 2 * STATEMENTS_PER_CUT_PAGE).await?;
    expect_that!(large.shapes(), eq(&small.shapes()));
    expect_that!(large.counts(), each(eq(&2)));

    let page = json
        .temporal()
        .query(temporal_query::after("2026-01-01T00:00:00Z".parse()?))
        .entity_type(&bin_type)
        .scope_q(format!("/{namespace}/cityA").as_str().parse::<ScopeQuery>()?)
        .limit(30)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(15)));
    let scoped = calls_after(&statistics, 3 * STATEMENTS_PER_CUT_PAGE).await?;
    expect_that!(scoped.shapes(), eq(&small.shapes()));
    expect_that!(scoped.counts(), each(eq(&3)));

    let page = json
        .temporal()
        .query(temporal_query::after("2026-01-01T00:00:00Z".parse()?).last_n(1))
        .entity_type(&bin_type)
        .limit(30)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(30)));
    calls_after(&statistics, 3 * STATEMENTS_PER_CUT_PAGE + STATEMENTS_PER_LAST_N_PAGE).await?;
    Ok(())
}
