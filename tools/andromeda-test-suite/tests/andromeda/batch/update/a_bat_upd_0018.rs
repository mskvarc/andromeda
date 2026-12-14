//! A side-effect job whose claim committed only after its lease lapsed is refused by its first replay and replayed once
//! by a later claim.

use andromeda_postgresql_schema::queue::PendingSideEffects;
use andromeda_postgresql_seaquery::test_trigger::{TriggerEvent, TriggerTiming};
use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_metrics::{BrokerMetric, MetricLabel, MetricsReading},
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
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::BatchUpdate,
    model::{Entity, EntityFragment, Lossless, NgsiLdMediaType},
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};
use std::time::Duration;
use tokio::time::sleep;

/// The Rooms the batch updates.
const ROOMS: usize = 3;
/// How long the claim is held once it waits: two seconds past the broker's six-second side-effect lease, so the
/// lease it set has lapsed by the time it commits.
const HELD_FOR: Duration = Duration::from_secs(8);
/// How long the endpoint is watched for a notification beyond the three owed.
const QUIET_WINDOW: Duration = Duration::from_secs(1);
/// The work queue of the side-effect jobs, as the queue metrics name it.
const SIDE_EFFECTS_QUEUE: &str = "pending-side-effects";

/// Pins: on a broker delivering notifications live, a batch update answered with Preference-Applied: respond-async
/// moves the temperature of three Rooms from 20 to 21 while the test holds the claim of the batch's side-effect job
/// after it set the job's lease and before it committed, for eight seconds against a six-second lease; once released,
/// the replay under the lapsed lease removes nothing and is refused, which the pending-side-effects queue counts as one
/// lease-lost outcome, a later claim replays the job, counted as one completed outcome, the queue empties, and a
/// Subscription watching the Rooms is notified of 21 once per Room
/// Clause: 5.8.6
/// Recorded: Andromeda extension, not v1.9.1: Prefer: respond-async on batch operations (IETF RFC 7240 section 4.1),
/// whose notifications, under live delivery, wait as a side-effect job that a replay removes under a live lease as
/// the first statement of the transaction that publishes its changes, so only one replay of a job can commit
#[gtest]
#[tokio::test]
async fn a_bat_upd_0018_a_side_effect_job_claimed_past_its_lease_is_refused_once_and_replayed_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Replayed)?;
    let server = SuiteConfig::get().map_err(Clone::clone)?.servers().server(BrokerRole::Replayed)?.clone();
    let queued = QueuedWork::at(&server)?;
    let sink = NotificationSink::start().await?;
    let outcomes = |reading: &MetricsReading, outcome: &str| {
        reading
            .sum_labelled_by(
                BrokerMetric::QueueOutcomes,
                &[(MetricLabel::Queue, SIDE_EFFECTS_QUEUE), (MetricLabel::Outcome, outcome)],
            )
            .unwrap_or_default()
    };
    let before = MetricsReading::of(BrokerRole::Replayed).await?;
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
        vec![HeldStatement::new(PendingSideEffects::Table, TriggerTiming::After, TriggerEvent::Update)],
    )
    .await?;
    let fragments = room_ids
        .iter()
        .map(|id| EntityFragment::for_entity(id.clone(), room_type.clone()).property("temperature", 21).build())
        .collect::<Result<Vec<_>, _>>()?;
    let request = respond_async(broker.unchecked(&BatchUpdate::builder().fragments(&fragments).build())?);
    let answer = broker.send_unchecked(request).await;
    expect_that!(&answer, async_applied(StatusCode::NO_CONTENT));
    retried(async || {
        verify_that!(hold.waiting().await?, eq(1))?;
        Ok(())
    })
    .await?;
    sleep(HELD_FOR).await;
    hold.release().await?;

    retried(async || {
        verify_that!(queued.side_effect_jobs().await?, eq(QueueDepth { queued: 0, leased: 0 }))?;
        Ok(())
    })
    .await?;
    sink.wait_for_at_least(1, ROOMS).await?;
    // Clause 5.8.6 notifies each change once: three Rooms changed, three notifications.
    expect_that!(sink.count_after(1, QUIET_WINDOW).await?, eq(ROOMS));
    for notification in &sink.received(1).await? {
        let notified = notification.entities(Lossless::Normalized)?;
        expect_that!(notified.data(), each(has_attribute("temperature", any_attribute().value(21))));
    }
    let after = MetricsReading::of(BrokerRole::Replayed).await?;
    expect_that!(outcomes(&after, "lease-lost") - outcomes(&before, "lease-lost"), approx_eq(1.0));
    expect_that!(outcomes(&after, "completed") - outcomes(&before, "completed"), approx_eq(1.0));
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
