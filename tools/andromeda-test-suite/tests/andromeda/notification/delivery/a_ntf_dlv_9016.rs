//! A write whose notification event cannot be stored leaves its Entity, its history and its deliveries as they were.

use andromeda_postgresql_schema::notification::NotificationEvents;
use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    config::SuiteConfig,
    delivery_queue::DeliveryQueue,
    entity_matcher::has_attribute,
    namespace::Namespace,
    notification_sink::NotificationSink,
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
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};

/// Pins: on a broker delivering notifications durably, an Update Attributes moving a Room's temperature from 20 to 21,
/// owed to a Subscription watching the Room, in a tenant whose `notification_events` refuses every insert, is answered
/// 500 `InternalError`, and afterwards the Room still reads 20, its Temporal Evolution holds only the instance 20, and
/// the Subscription has no delivery queued
/// Clause: 5.6.2, 4.3.1, 5.8.6
/// Recorded: Andromeda design, not v1.9.1: under durable delivery (`notifications.delivery.mode` durable on
/// broker-durable) the Entity row, its history rows and the notification event and deliveries it owes commit in one
/// PostgreSQL transaction, so a refused event insert rolls the Entity row and its history back with it
/// Tenant: private (the test puts a trigger on its tenant's `notification_events`, which every durable write of a shared
/// tenant would meet)
#[gtest]
#[tokio::test]
async fn a_ntf_dlv_9016_a_write_whose_notification_event_is_refused_leaves_its_entity_history_and_deliveries_as_they_were() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker_durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&broker_durable, &namespace).await?;
    let database = database_of(&broker_durable, &namespace.tenant()?).await?;
    let queue = DeliveryQueue::of(BrokerRole::Durable, &database)?;
    let server = SuiteConfig::get().map_err(Clone::clone)?.servers().database(BrokerRole::Durable, &database)?;
    let sink = NotificationSink::start().await?;
    let room_type = namespace.entity_type("Room")?;
    let room_id = namespace.urn("Room", 1)?;
    let room = Entity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("temperature", 20)
        .build()?;
    tenant.entities().create(&room).send().await?.done()?;
    let subscription_id = namespace.subscription_id(1)?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([room_type.as_str()])
        .watched_attributes(["temperature"])
        .notification_triggers([NotificationTrigger::AttributeUpdated])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    tenant.subscriptions().create(&subscription).send().await?;
    let refusal = RefusedInserts::install(&server, NotificationEvents::Table).await?;
    let fragment = EntityFragment::builder().property("temperature", 21).build()?;
    let answer = tenant.with_responses().entities().update_attributes(&room_id, &fragment).send().await;
    refusal.remove().await?;

    expect_that!(&answer, problem(StatusCode::INTERNAL_SERVER_ERROR, ErrorType::InternalError));
    expect_that!(queue.deliveries_of(&subscription_id).await?, is_empty());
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
