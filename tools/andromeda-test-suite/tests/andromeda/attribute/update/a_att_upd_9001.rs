//! An Update Attributes whose history cannot be stored leaves the Entity and its history as they were.

use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    config::SuiteConfig,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
    relation_trigger::RefusedInserts,
    tenant_management::database_of,
    values_matcher::{has_values, pair},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, ErrorType, NgsiLdMediaType},
    query::temporal_query::{self, TemporalProperty},
};

/// Pins: an Update Attributes moving a Room's temperature from 20 to 21, in a tenant whose `attribute_history` refuses
/// every insert, is answered 500 `InternalError`, and afterwards the Room still reads 20 and its Temporal Evolution
/// holds only the instance 20
/// Clause: 5.6.2, 4.3.1
/// Recorded: Andromeda design, not v1.9.1: the Entity row and the history rows its write produces commit in one
/// PostgreSQL transaction, so a refused history insert rolls the Entity row back with it
/// Tenant: private (the test puts a trigger on its tenant's `attribute_history`, which every write of a shared tenant
/// would meet)
#[gtest]
#[tokio::test]
async fn a_att_upd_9001_an_update_whose_history_insert_is_refused_leaves_the_entity_and_its_history_as_they_were() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker_durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&broker_durable, &namespace).await?;
    let database = database_of(&broker_durable, &namespace.tenant()?).await?;
    let server = SuiteConfig::get().map_err(Clone::clone)?.servers().database(BrokerRole::Durable, &database)?;
    let room_type = namespace.entity_type("Room")?;
    let room_id = namespace.urn("Room", 1)?;
    let room = Entity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("temperature", 20)
        .build()?;
    tenant.entities().create(&room).send().await?.done()?;
    let refusal = RefusedInserts::install(&server, AttributeHistory::Table).await?;
    let fragment = EntityFragment::builder().property("temperature", 21).build()?;
    let answer = tenant.with_responses().entities().update_attributes(&room_id, &fragment).send().await;
    refusal.remove().await?;

    expect_that!(&answer, problem(StatusCode::INTERNAL_SERVER_ERROR, ErrorType::InternalError));
    let stored = tenant.entities().retrieve(&room_id).send().await?;
    expect_that!(stored.body(), has_attribute("temperature", any_attribute().value(20)));
    // Core write history is recorded on this broker; the instances carry no observedAt, so the query selects them by
    // modifiedAt.
    let page = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query_values(temporal_query::after("2000-01-01T00:00:00Z".parse()?).time_property(TemporalProperty::ModifiedAt))
        .entity_type(&room_type)
        .attrs(vec!["temperature".parse()?])
        .limit(100)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    expect_that!(page.items(), each(has_values("temperature", all!(len(eq(1)), contains(pair().value(20))))));
    Ok(())
}
