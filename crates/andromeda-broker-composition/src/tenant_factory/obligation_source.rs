//! What a tenant owes its background passes, read from its own database, for
//! the background pacer to decide which timers are owed work.
//!
//! Each obligation is served by the timers of one kind of pass, so the read
//! answers when each falls due rather than only the earliest of them: a tenant
//! woken for its periodic notifications runs the periodic sweep, and its expiry
//! sweeps and queue drains rest until their own obligations fall due.

use andromeda_postgresql_context_store::{
    error::ContextStoreError,
    pending_work::context_obligations::{ContextObligations, context_obligations},
};
use andromeda_postgresql_temporal_store::{
    columnstore_capability::ColumnstoreSupport,
    history_due::{HistoryDue, HistorySchedule, history_due},
};
use andromeda_subscription_forwarding::receiver::ReceiverEndpoint;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use std::time::SystemTime;
use thiserror::Error;

/// One obligation of a tenant, and the passes that serve it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::EnumIter)]
pub(crate) enum Obligation {
    /// A claimable durable notification delivery, served by the
    /// notification-delivery drain.
    NotificationDelivery,
    /// A claimable Snapshot status notification, served by its drain.
    SnapshotStatusDelivery,
    /// A claimable entity side effect, served by its drain.
    SideEffect,
    /// A claimable temporal append intent, served by its drain.
    TemporalAppend,
    /// A preparing Snapshot's next tick, served by the preparation recovery.
    SnapshotPreparation,
    /// An entity or attribute `expiresAt`, served by the entity expiry sweep.
    EntityExpiry,
    /// A Subscription `expiresAt`, served by the expiry sweeps of both kinds.
    SubscriptionExpiry,
    /// A Context Source Registration `expiresAt`, served by its expiry sweep.
    RegistrationExpiry,
    /// A Snapshot `expiresAt`, or a branch schema its control record outlived,
    /// served by the Snapshot expiry sweep.
    SnapshotExpiry,
    /// An Entity Map `expiresAt`, served by its expiry sweep.
    EntityMapExpiry,
    /// A posted query `expiresAt`, served by its expiry sweep.
    PostedQueryExpiry,
    /// A `"Cached"` `@context` expiry, served by the clause 5.13.1
    /// invalidation.
    CachedContextExpiry,
    /// A copy placement, receiver update or receiver adoption of the
    /// distributed subscription side, served by the placement resumption.
    SubscriptionForwarding,
    /// A periodic subscription's grid point, served by the periodic sweeps of
    /// both kinds.
    PeriodicNotification,
    /// A history chunk due for the columnstore, served by the conversion
    /// sweep.
    HistoryConversion,
    /// A history chunk due for retention, served by the retention sweep.
    HistoryRetention,
}

/// What a pass serving one obligation may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PassReach {
    /// Only what the obligations are read from: when each periodic
    /// Subscription was last notified.
    Obligations,
    /// The tenant's data too, which the work only a write can create (the
    /// gauges, the census fold, the cleanups, the spatial catch-up, the
    /// history sweeps) observes.
    Data,
}

impl Obligation {
    /// What a pass serving this obligation may change.
    ///
    /// A periodic sweep pass selects the Subscriptions due and hands each to an
    /// evaluation that records the grid point it answered, which only the
    /// obligations read. Every other pass may write the tenant's data.
    pub(crate) const fn reach(self) -> PassReach {
        match self {
            Obligation::PeriodicNotification => PassReach::Obligations,
            Obligation::NotificationDelivery
            | Obligation::SnapshotStatusDelivery
            | Obligation::SideEffect
            | Obligation::TemporalAppend
            | Obligation::SnapshotPreparation
            | Obligation::EntityExpiry
            | Obligation::SubscriptionExpiry
            | Obligation::RegistrationExpiry
            | Obligation::SnapshotExpiry
            | Obligation::EntityMapExpiry
            | Obligation::PostedQueryExpiry
            | Obligation::CachedContextExpiry
            | Obligation::SubscriptionForwarding
            | Obligation::HistoryConversion
            | Obligation::HistoryRetention => PassReach::Data,
        }
    }
}

/// When each obligation of a tenant next falls due, `None` for one with
/// nothing outstanding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DueObligations {
    /// The context store's obligations.
    context: ContextObligations,
    /// The history's obligations.
    history: HistoryDue,
}

impl DueObligations {
    /// The obligations the context store and the history read.
    pub(crate) const fn new(context: ContextObligations, history: HistoryDue) -> DueObligations {
        DueObligations { context, history }
    }

    /// When `obligation` next falls due, `None` when nothing of it is
    /// outstanding; an instant in the past is due now.
    pub(crate) fn due(&self, obligation: Obligation) -> Option<SystemTime> {
        self.instant(obligation).map(SystemTime::from)
    }

    /// The earliest instant any obligation falls due, `None` when nothing is
    /// outstanding.
    pub(crate) fn earliest(&self) -> Option<SystemTime> {
        self.context.earliest().into_iter().chain(self.history.earliest()).min().map(SystemTime::from)
    }

    /// The instant the read holds for `obligation`.
    const fn instant(&self, obligation: Obligation) -> Option<DateTime<Utc>> {
        match obligation {
            Obligation::NotificationDelivery => self.context.notification_delivery,
            Obligation::SnapshotStatusDelivery => self.context.snapshot_status_delivery,
            Obligation::SideEffect => self.context.side_effect,
            Obligation::TemporalAppend => self.context.temporal_append,
            Obligation::SnapshotPreparation => self.context.snapshot_preparation,
            Obligation::EntityExpiry => self.context.entity_expiry,
            Obligation::SubscriptionExpiry => self.context.subscription_expiry,
            Obligation::RegistrationExpiry => self.context.registration_expiry,
            Obligation::SnapshotExpiry => self.context.snapshot_expiry,
            Obligation::EntityMapExpiry => self.context.entity_map_expiry,
            Obligation::PostedQueryExpiry => self.context.posted_query_expiry,
            Obligation::CachedContextExpiry => self.context.cached_context_expiry,
            Obligation::SubscriptionForwarding => self.context.subscription_forwarding,
            Obligation::PeriodicNotification => self.context.periodic_notification,
            Obligation::HistoryConversion => self.history.conversion,
            Obligation::HistoryRetention => self.history.retention,
        }
    }

    /// Obligations of which only `obligation` is outstanding, due at `at`.
    #[cfg(test)]
    pub(crate) fn only(obligation: Obligation, at: SystemTime) -> DueObligations {
        let at = Some(DateTime::<Utc>::from(at));
        let mut obligations = DueObligations::default();
        match obligation {
            Obligation::NotificationDelivery => obligations.context.notification_delivery = at,
            Obligation::SnapshotStatusDelivery => obligations.context.snapshot_status_delivery = at,
            Obligation::SideEffect => obligations.context.side_effect = at,
            Obligation::TemporalAppend => obligations.context.temporal_append = at,
            Obligation::SnapshotPreparation => obligations.context.snapshot_preparation = at,
            Obligation::EntityExpiry => obligations.context.entity_expiry = at,
            Obligation::SubscriptionExpiry => obligations.context.subscription_expiry = at,
            Obligation::RegistrationExpiry => obligations.context.registration_expiry = at,
            Obligation::SnapshotExpiry => obligations.context.snapshot_expiry = at,
            Obligation::EntityMapExpiry => obligations.context.entity_map_expiry = at,
            Obligation::PostedQueryExpiry => obligations.context.posted_query_expiry = at,
            Obligation::CachedContextExpiry => obligations.context.cached_context_expiry = at,
            Obligation::SubscriptionForwarding => obligations.context.subscription_forwarding = at,
            Obligation::PeriodicNotification => obligations.context.periodic_notification = at,
            Obligation::HistoryConversion => obligations.history.conversion = at,
            Obligation::HistoryRetention => obligations.history.retention = at,
        }
        obligations
    }
}

/// Why a tenant's obligations could not be read.
#[derive(Debug, Error)]
pub(crate) enum ObligationReadError {
    /// The context store's obligations could not be read.
    #[error("the tenant's context store obligations could not be read: {0}")]
    Context(#[from] ContextStoreError),
    /// The history's obligations could not be read.
    #[error("the tenant's history obligations could not be read: {0}")]
    History(#[from] sqlx::Error),
}

/// Where a tenant's obligations are read from.
#[async_trait]
pub(crate) trait ObligationSource: Send + Sync + 'static {
    /// When each obligation falls due.
    async fn due_obligations(&self) -> Result<DueObligations, ObligationReadError>;
}

/// A tenant owing nothing, for the tests of work the pacer runs.
#[cfg(test)]
pub(crate) struct NothingOwed;

#[cfg(test)]
#[async_trait]
impl ObligationSource for NothingOwed {
    async fn due_obligations(&self) -> Result<DueObligations, ObligationReadError> {
        Ok(DueObligations::default())
    }
}

/// The tenant's own database, read over its background pool.
pub(crate) struct TenantObligations {
    /// The tenant's background pool.
    pool: PgPool,
    /// The receiver the distributed subscription side has context sources
    /// notify, `None` when it does not run.
    forwarding: Option<ReceiverEndpoint>,
    /// The horizons the history sweeps act on.
    history: HistorySchedule,
    /// The columnstore support of the tenant's edition.
    columnstore: ColumnstoreSupport,
}

impl TenantObligations {
    /// Read obligations over `pool`, those of the distributed subscription
    /// side among them when it notifies context sources at `forwarding`, and
    /// the history's under `history` on an edition of `columnstore` support.
    pub(crate) fn new(pool: &PgPool, forwarding: Option<ReceiverEndpoint>, history: HistorySchedule, columnstore: ColumnstoreSupport) -> TenantObligations {
        TenantObligations {
            pool: pool.clone(),
            forwarding,
            history,
            columnstore,
        }
    }
}

#[async_trait]
impl ObligationSource for TenantObligations {
    async fn due_obligations(&self) -> Result<DueObligations, ObligationReadError> {
        read_due_obligations(&self.pool, self.forwarding.as_ref(), self.history, self.columnstore).await
    }
}

/// When each obligation of the tenant database behind `pool` falls due: the
/// context store's, those of the distributed subscription side among them when
/// it notifies context sources at `forwarding`, and the history's under
/// `history` on an edition of `columnstore` support.
///
/// # Errors
///
/// Returns [`ObligationReadError`] when either store's read fails.
pub(crate) async fn read_due_obligations(
    pool: &PgPool,
    forwarding: Option<&ReceiverEndpoint>,
    history: HistorySchedule,
    columnstore: ColumnstoreSupport,
) -> Result<DueObligations, ObligationReadError> {
    let context = context_obligations(pool, forwarding).await?;
    let mut connection = pool.acquire().await?;
    let history = history_due(&mut connection, columnstore, history).await?;
    Ok(DueObligations::new(context, history))
}
