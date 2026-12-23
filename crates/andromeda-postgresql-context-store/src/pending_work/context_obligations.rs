//! When each of a tenant's context store obligations next falls due.
//!
//! A tenant no request is touching still owes the work its queues, expiries and
//! periodic subscriptions hold, and each kind of it is served by a background
//! pass of its own. The live branch's queue and expiry sources are one
//! statement of index-backed scalar subqueries, one column per obligation,
//! each served by the same partial or expression index the owning worker's
//! claim uses; each published Snapshot branch's delivery queue is a statement
//! of its own; and the periodic-notification source is computed from each
//! active subscription's grid anchor, interval and last answered sweep instant
//! with the shared [`next_interval_due`] grid, so the probe and the delivery
//! drain agree on when a subscription is next due.
//!
//! The live statement's text never changes for the process, and each Snapshot
//! branch's statement is planned once per connection however the Snapshot set
//! churns. A Snapshot reaped between the branch enumeration and its read has
//! dropped its queue with its schema, so the missing relation means that branch
//! owes nothing.

use crate::{
    error::ContextStoreError,
    notification_delivery::branches::{drainable_targets, is_reaped_relation},
    pending_work::due_sources::{ObligationColumn, branch_delivery_due_select, obligations_select},
    subscription_store::{delivery_state::interval_anchor_select, periodic_due::unexpired_at, status_code::status_is},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_model::subscription::SubscriptionStatus;
use andromeda_postgresql_schema::subscriptions::Subscriptions;
use andromeda_postgresql_seaquery::{clock::now, statement::Statement};
use andromeda_subscription::interval_schedule::{interval_duration, next_interval_due};
use andromeda_subscription_forwarding::placement_terms::PlacementTerms;
use chrono::{DateTime, Utc};
use sea_query::{Expr, ExprTrait, SelectStatement};
use sqlx::{PgPool, Row, postgres::PgRow};

/// When each obligation of a tenant's context store next falls due, `None` for
/// one with nothing outstanding. An instant may lie in the past: the work is
/// overdue and due now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContextObligations {
    /// The earliest claimable durable notification delivery, of the live
    /// branch or a published Snapshot branch, retries included.
    pub notification_delivery: Option<DateTime<Utc>>,
    /// The earliest claimable Snapshot status notification.
    pub snapshot_status_delivery: Option<DateTime<Utc>>,
    /// The earliest claimable entity side effect.
    pub side_effect: Option<DateTime<Utc>>,
    /// The earliest claimable temporal append intent.
    pub temporal_append: Option<DateTime<Utc>>,
    /// When the earliest preparing Snapshot next needs a preparation tick.
    pub snapshot_preparation: Option<DateTime<Utc>>,
    /// The earliest entity or attribute `expiresAt`.
    pub entity_expiry: Option<DateTime<Utc>>,
    /// The earliest `expiresAt` of a Subscription of either kind not yet
    /// expired.
    pub subscription_expiry: Option<DateTime<Utc>>,
    /// The earliest Context Source Registration `expiresAt`.
    pub registration_expiry: Option<DateTime<Utc>>,
    /// The earliest Snapshot `expiresAt`, or now while a branch schema outlives
    /// its control record.
    pub snapshot_expiry: Option<DateTime<Utc>>,
    /// The earliest Entity Map `expiresAt`.
    pub entity_map_expiry: Option<DateTime<Utc>>,
    /// The earliest posted query `expiresAt`.
    pub posted_query_expiry: Option<DateTime<Utc>>,
    /// The earliest expiry of a `"Cached"` `@context` (clause 5.13.1).
    pub cached_context_expiry: Option<DateTime<Utc>>,
    /// The end of an unsettled copy claim's lease, the instant an owed update of
    /// a companion or copy or the deletion of a withdrawn copy is due, or now
    /// while the terms copies are placed under are not the ones adopted last;
    /// read only while the distributed subscription side runs.
    pub subscription_forwarding: Option<DateTime<Utc>>,
    /// The earliest grid point a periodic subscription of either kind owes a
    /// notification at (clauses 5.8.6 and 5.11.7).
    pub periodic_notification: Option<DateTime<Utc>>,
}

impl ContextObligations {
    /// The earliest instant any obligation falls due, `None` when nothing is
    /// outstanding.
    #[must_use]
    pub fn earliest(&self) -> Option<DateTime<Utc>> {
        [
            self.notification_delivery,
            self.snapshot_status_delivery,
            self.side_effect,
            self.temporal_append,
            self.snapshot_preparation,
            self.entity_expiry,
            self.subscription_expiry,
            self.registration_expiry,
            self.snapshot_expiry,
            self.entity_map_expiry,
            self.posted_query_expiry,
            self.cached_context_expiry,
            self.subscription_forwarding,
            self.periodic_notification,
        ]
        .into_iter()
        .flatten()
        .min()
    }
}

/// When each obligation of the database behind `pool` next falls due,
/// reading the obligations of the distributed subscription side when it
/// places its copies under `forwarding`.
///
/// The live branch's statement, one delivery-queue read per published Snapshot
/// branch, and the periodic-notification anchors. It serves both the wake
/// loop's probe of a dormant tenant, over the probe's connection, and a
/// resident tenant pacing its own sweeps, over its serving pool.
///
/// # Errors
///
/// Returns the classified database failure of any read.
pub async fn context_obligations(pool: &PgPool, forwarding: Option<&PlacementTerms>) -> Result<ContextObligations, ContextStoreError> {
    let live = obligations_select(forwarding).to_query().fetch_one(pool).await?;
    let anchors: Vec<(DateTime<Utc>, f64, Option<DateTime<Utc>>)> = interval_probe_select().to_query_as().fetch_all(pool).await?;
    Ok(ContextObligations {
        notification_delivery: [due(&live, ObligationColumn::NotificationDelivery)?, branch_delivery_due(pool).await?]
            .into_iter()
            .flatten()
            .min(),
        snapshot_status_delivery: due(&live, ObligationColumn::SnapshotStatusDelivery)?,
        side_effect: due(&live, ObligationColumn::SideEffect)?,
        temporal_append: due(&live, ObligationColumn::TemporalAppend)?,
        snapshot_preparation: due(&live, ObligationColumn::SnapshotPreparation)?,
        entity_expiry: due(&live, ObligationColumn::EntityExpiry)?,
        subscription_expiry: due(&live, ObligationColumn::SubscriptionExpiry)?,
        registration_expiry: due(&live, ObligationColumn::RegistrationExpiry)?,
        snapshot_expiry: due(&live, ObligationColumn::SnapshotExpiry)?,
        entity_map_expiry: due(&live, ObligationColumn::EntityMapExpiry)?,
        posted_query_expiry: due(&live, ObligationColumn::PostedQueryExpiry)?,
        cached_context_expiry: due(&live, ObligationColumn::CachedContextExpiry)?,
        subscription_forwarding: match forwarding {
            Some(_) => due(&live, ObligationColumn::SubscriptionForwarding)?,
            None => None,
        },
        periodic_notification: earliest_interval_due(anchors),
    })
}

/// The instant `row` holds under `column`.
fn due(row: &PgRow, column: ObligationColumn) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    row.try_get(column.name())
}

/// The earliest claimable delivery of the published Snapshot branches' queues,
/// which the delivery drain sweeps beside the live one.
async fn branch_delivery_due(pool: &PgPool) -> Result<Option<DateTime<Utc>>, ContextStoreError> {
    let mut earliest: Option<DateTime<Utc>> = None;
    for branch in drainable_targets(pool).await? {
        match branch {
            ContextTarget::Live => {}
            ContextTarget::Snapshot(_) => match branch_delivery_due_select(&branch).to_query_scalar().fetch_one(pool).await {
                Ok(due) => earliest = [earliest, due].into_iter().flatten().min(),
                Err(error) if is_reaped_relation(&error) => {}
                Err(error) => return Err(error.into()),
            },
        }
    }
    Ok(earliest)
}

/// The earliest instant any periodic subscription owes a notification.
///
/// A subscription owes the first grid point after the sweep instant it last
/// answered at, or its first grid point when it never has. When the tenant has
/// been dormant across that point it is in the past, so the probe reports the
/// subscription as due now and the tenant is woken to deliver, rather than
/// the next grid point after now, which would always be a period in the future
/// and would never wake an overdue subscription. The sweep records the instant
/// it answers at, so the next probe sees the following grid point.
fn earliest_interval_due(anchors: Vec<(DateTime<Utc>, f64, Option<DateTime<Utc>>)>) -> Option<DateTime<Utc>> {
    anchors
        .into_iter()
        .filter_map(|(anchor, seconds, tick)| interval_duration(seconds).and_then(|interval| next_interval_due(anchor, interval, tick.unwrap_or(anchor))))
        .min()
}

/// The active periodic subscriptions' grid anchors and intervals, for entity
/// subscriptions (clause 5.8.6) and context source subscriptions (clause
/// 5.11.7) alike, which share the table, so the caller can compute the
/// soonest next-due with the shared grid.
///
/// Only an active subscription still in force is owed a periodic notification:
/// a paused one sends nothing, and once `expiresAt` has passed "notifications
/// will no longer be sent" (clause 5.8.1.4), even before the expiry sweep has
/// marked it expired. Counting either would report the tenant due forever.
fn interval_probe_select() -> SelectStatement {
    let mut select = interval_anchor_select(&ContextTarget::Live);
    select
        .and_where(Expr::col((Subscriptions::Table, Subscriptions::TimeInterval)).is_not_null())
        .and_where(Expr::col((Subscriptions::Table, Subscriptions::TimeInterval)).gt(0.0))
        .and_where(status_is(SubscriptionStatus::Active))
        .cond_where(unexpired_at(now()));
    select
}

#[cfg(test)]
mod tests {
    use crate::pending_work::context_obligations::{earliest_interval_due, interval_probe_select};
    use chrono::{Duration, Utc};
    use sea_query::PostgresQueryBuilder;

    #[test]
    fn the_probe_reports_an_overdue_interval_as_due_now() {
        let now = Utc::now();
        // Created 100 s ago on a 5 s grid and last answered 50 s ago, the
        // subscription owes the grid point 55 s after its creation.
        let created = now - Duration::seconds(100);
        let answered = now - Duration::seconds(50);
        let due = earliest_interval_due(vec![(created, 5.0, Some(answered))]);
        assert_eq!(due, Some(created + Duration::seconds(55)));
        assert!(
            due.is_some_and(|instant| instant <= now),
            "an overdue interval subscription is due now, got {due:?}"
        );

        let never_answered = earliest_interval_due(vec![(created, 5.0, None)]);
        assert_eq!(
            never_answered,
            Some(created + Duration::seconds(5)),
            "a subscription never answered owes its first grid point"
        );

        let ahead = earliest_interval_due(vec![(now, 5.0, None)]);
        assert!(
            ahead.is_some_and(|instant| instant > now),
            "a fresh interval subscription is due a period ahead, got {ahead:?}"
        );

        assert_eq!(
            earliest_interval_due(vec![(now, 0.0, None)]),
            None,
            "a non-positive interval yields no due instant"
        );
    }

    /// Entity and context source subscriptions share the table, so one source
    /// serves both kinds of periodic notification.
    #[test]
    fn the_interval_source_reads_every_kind_of_subscription() {
        let interval_sql = interval_probe_select().to_string(PostgresQueryBuilder);
        assert!(!interval_sql.contains("\"kind\""), "no kind filter narrows the periodic source: {interval_sql}");
    }

    /// Neither a paused subscription nor one past its `expiresAt` is owed a
    /// periodic notification, so neither keeps the tenant due.
    #[test]
    fn the_interval_source_reads_active_subscriptions_still_in_force() {
        let interval_sql = interval_probe_select().to_string(PostgresQueryBuilder);
        assert!(
            interval_sql.contains("\"subscriptions\".\"status\" = 1"),
            "the interval source reads active subscriptions only: {interval_sql}"
        );
        assert!(
            interval_sql.contains("(\"subscriptions\".\"expires_at\" IS NULL OR \"subscriptions\".\"expires_at\" > NOW())"),
            "the interval source reads subscriptions still in force only: {interval_sql}"
        );
        assert!(
            interval_sql.contains("\"time_interval\""),
            "the interval source reads the period: {interval_sql}"
        );
    }
}
