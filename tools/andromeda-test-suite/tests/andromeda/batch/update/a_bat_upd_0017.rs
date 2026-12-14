//! A batch answered early whose history and notifications a killed broker left unfinished is finished once after the
//! broker starts again.

use andromeda_postgresql_schema::{queue::PendingSideEffects, temporal::AttributeHistory};
use andromeda_postgresql_seaquery::test_trigger::{TriggerEvent, TriggerTiming};
use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_process::BrokerProcess,
    broker_role::BrokerRole,
    config::SuiteConfig,
    entity_matcher::has_attribute,
    eventually::retried,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    queued_work::{QueueDepth, QueuedWork},
    relation_trigger::{HeldStatement, StatementHold},
    respond_async::{async_applied, respond_async},
    values_matcher::{has_values, pair},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::BatchUpdate},
    model::{Entity, EntityFragment, Lossless, NgsiLdMediaType},
    query::temporal_query::{self, TemporalProperty},
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};
use std::time::Duration;

/// The Rooms the batch updates.
const ROOMS: usize = 3;
/// How long the endpoint is watched for a notification beyond the three owed.
const QUIET_WINDOW: Duration = Duration::from_secs(1);

/// Pins: on a broker delivering notifications live, a batch update answered with Preference-Applied: respond-async
/// moves the temperature of three Rooms from 20 to 21 while the test holds the application of the batch's queued
/// history at its first history row and the replay of its queued notifications right after the replay removed its
/// job, both inside their transactions and both claimed under a committed lease; the broker is killed with SIGKILL
/// while both wait and started again, and then both queues empty, each Room reads 21, each Room's Temporal Evolution
/// holds the instances 20 and 21, each once, and a Subscription watching the Rooms is notified of 21 once per Room
/// Clause: 4.3.1, 5.8.6
/// Recorded: Andromeda extension, not v1.9.1: Prefer: respond-async on batch operations (IETF RFC 7240 section 4.1),
/// whose history waits as intents and whose notifications, under live delivery, wait as a side-effect job, each
/// claimed under a six-second lease (broker-crashed-live) that a killed broker leaves to lapse; work is applied under
/// the identity of the write that queued it, so finishing it after a kill applies it once
#[gtest]
#[tokio::test]
async fn a_bat_upd_0017_a_batch_answered_early_whose_queued_work_a_killed_broker_left_is_finished_once_after_the_start() -> Result<()> {
    let namespace = Namespace::fresh();
    let process = BrokerProcess::of(BrokerRole::CrashedLive)?;
    let broker = broker::client(BrokerRole::CrashedLive)?;
    let server = SuiteConfig::get().map_err(Clone::clone)?.servers().server(BrokerRole::CrashedLive)?.clone();
    let queued = QueuedWork::at(&server)?;
    let sink = NotificationSink::start().await?;
    let room_type = namespace.entity_type("Room")?;
    let room_ids = (1..=ROOMS).map(|n| namespace.urn("Room", n)).collect::<Result<Vec<_>, _>>()?;
    let rooms = room_ids
        .iter()
        .map(|id| {
            Entity::builder()
                .id(id.clone())
                .entity_type(room_type.clone())
                .property("temperature", 20)
                .build()
        })
        .collect::<Result<Vec<_>, _>>()?;
    broker.entities().batch_create(&rooms).send().await?.done()?;
    let subscription_id = namespace.subscription_id(1)?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([room_type.as_str()])
        .watched_attributes(["temperature"])
        .notification_triggers([NotificationTrigger::AttributeUpdated])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let hold = StatementHold::seize(
        &server,
        vec![
            HeldStatement::new(AttributeHistory::Table, TriggerTiming::Before, TriggerEvent::Insert),
            HeldStatement::new(PendingSideEffects::Table, TriggerTiming::After, TriggerEvent::Delete),
        ],
    )
    .await?;
    let fragments = room_ids
        .iter()
        .map(|id| EntityFragment::for_entity(id.clone(), room_type.clone()).property("temperature", 21).build())
        .collect::<Result<Vec<_>, _>>()?;
    let request = respond_async(broker.unchecked(&BatchUpdate::builder().fragments(&fragments).build())?);
    let answer = broker.send_unchecked(request).await;
    expect_that!(&answer, async_applied(StatusCode::NO_CONTENT));
    // Both claims committed their leases, and both pieces of work wait at their trigger.
    retried(async || {
        verify_that!(queued.history_intents().await?.leased, eq(i64::try_from(ROOMS)?))?;
        verify_that!(queued.side_effect_jobs().await?.leased, eq(1))?;
        verify_that!(hold.waiting().await?, eq(2))?;
        Ok(())
    })
    .await?;
    process.kill().await?;
    hold.release().await?;
    process.start().await?;

    retried(async || {
        verify_that!(queued.history_intents().await?, eq(QueueDepth { queued: 0, leased: 0 }))?;
        verify_that!(queued.side_effect_jobs().await?, eq(QueueDepth { queued: 0, leased: 0 }))?;
        Ok(())
    })
    .await?;
    sink.wait_for_at_least(1, ROOMS).await?;
    // Clause 5.8.6 notifies each change once: three Rooms changed, three notifications.
    expect_that!(sink.count_after(1, QUIET_WINDOW).await?, eq(ROOMS));
    for notification in &sink.received(1).await? {
        let notified = notification.entities(Lossless::Normalized)?;
        expect_that!(notified.data(), len(eq(1)));
        expect_that!(notified.data(), each(has_attribute("temperature", any_attribute().value(21))));
    }
    for room_id in &room_ids {
        let stored = broker.entities().retrieve(room_id).send().await?;
        expect_that!(stored.body(), has_attribute("temperature", any_attribute().value(21)));
    }
    // Core write history is recorded on this broker; the instances carry no observedAt, so the query selects them by
    // modifiedAt.
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query_values(temporal_query::after("2000-01-01T00:00:00Z".parse()?).time_property(TemporalProperty::ModifiedAt))
        .entity_type(&room_type)
        .attrs(vec!["temperature".parse()?])
        .limit(100)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(ROOMS)));
    expect_that!(
        page.items(),
        each(has_values(
            "temperature",
            all!(len(eq(2)), contains(pair().value(20)), contains(pair().value(21)))
        ))
    );
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
