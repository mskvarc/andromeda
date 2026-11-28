//! Runtime resources owned by one tenant and their shutdown order.

use crate::{
    context_hit_flush::ContextHitFlush,
    tenant_factory::{
        background_pacer::BackgroundPacer,
        due_work_check::TenantDueWork,
        obligation_source::ObligationSource,
        periodic_due::PeriodicDue,
        tasks::TaskSupervision,
        tenant_pools::TenantPools,
    },
};
use andromeda_delivery::{dispatch::TransportDispatcher, mqtt::pool::MqttTransportPool};
use andromeda_notification::pending_change::PendingCommits;
use andromeda_task_runtime::supervisor::TaskSupervisor;
use andromeda_tenancy::{
    due_work::DueWorkSource,
    state_factory::{RuntimeActivity, TenantRuntime},
    teardown_bound::TeardownBound,
};
use async_trait::async_trait;
use sqlx::PgPool;
use std::{sync::Arc, time::SystemTime};
use tokio_util::task::TaskTracker;
use tracing::info;

/// Everything one tenant's runtime holds open.
pub(crate) struct BrokerTenantRuntime {
    /// Context hit accounting, drained after the transport stops so the last
    /// hits land before the pool closes; `None` when the engine counts none.
    hit_flush: Option<Arc<ContextHitFlush>>,
    /// The hand-offs of committed changes to notification evaluation.
    handoffs: Vec<TaskTracker>,
    /// The committed changes handed to live evaluation and not yet evaluated.
    commits: Arc<PendingCommits>,
    /// The tenant's notification transports, shut down once no task can send.
    transport: Arc<TransportDispatcher>,
    /// The tenant's pools, closed last.
    pools: TenantPools,
    /// Supervisor of the tenant's registered tasks, shut down first.
    task_supervisor: TaskSupervisor,
    /// Paces the tenant's sweeps; told of every use of the runtime.
    pacer: Arc<BackgroundPacer>,
    /// Where the tenant's earliest outstanding obligation is read, the read
    /// the pacer takes.
    obligations: Arc<dyn ObligationSource>,
    /// When the tenant's periodic notification sweeps are next due.
    periodic_due: Arc<PeriodicDue>,
}

impl BrokerTenantRuntime {
    /// Assemble the runtime from the tenant's started workers and the
    /// resources they share.
    pub(super) fn new(
        hit_flush: Option<Arc<ContextHitFlush>>,
        supervision: TaskSupervision,
        transport: Arc<TransportDispatcher>,
        pools: TenantPools,
        pacer: Arc<BackgroundPacer>,
        obligations: Arc<dyn ObligationSource>,
        periodic_due: Arc<PeriodicDue>,
    ) -> BrokerTenantRuntime {
        let TaskSupervision {
            handoffs,
            commits,
            task_supervisor,
        } = supervision;
        BrokerTenantRuntime {
            hit_flush,
            handoffs,
            commits,
            transport,
            pools,
            task_supervisor,
            pacer,
            obligations,
            periodic_due,
        }
    }

    /// Return the tenant's shared MQTT connection pool.
    pub(super) fn mqtt_pool(&self) -> &Arc<MqttTransportPool> {
        self.transport.mqtt_pool()
    }

    /// The supervisor of the tenant's background tasks.
    pub(crate) const fn task_supervisor(&self) -> &TaskSupervisor {
        &self.task_supervisor
    }

    /// The tenant's serving pool.
    pub(super) const fn pool(&self) -> &PgPool {
        &self.pools.serving
    }
}

#[async_trait]
impl TenantRuntime for BrokerTenantRuntime {
    async fn shutdown(self, bound: TeardownBound) {
        stop_supervised_tasks(&self.task_supervisor, bound).await;
        wait_for_handoffs(&self.handoffs).await;
        info!(event = "tenant_background_tasks_stopped");
        self.transport.shutdown().await;
        if let Some(flush) = &self.hit_flush {
            flush.drain().await;
        }
        info!(event = "tenant_context_hits_flushed");
        self.pools.close().await;
        info!(event = "tenant_pool_closed");
    }

    fn activity(&self) -> Arc<dyn RuntimeActivity> {
        Arc::clone(&self.pacer) as Arc<dyn RuntimeActivity>
    }

    fn next_periodic_due(&self) -> Option<SystemTime> {
        self.periodic_due.earliest()
    }

    fn undelivered_changes(&self) -> usize {
        self.commits.count()
    }

    fn due_work(&self) -> Arc<dyn DueWorkSource> {
        Arc::new(TenantDueWork::new(Arc::clone(&self.obligations), Arc::clone(&self.commits)))
    }
}

/// Stop the tenant's supervised tasks, each within its grace period and by
/// the deadline when the broker is stopping.
async fn stop_supervised_tasks(supervisor: &TaskSupervisor, bound: TeardownBound) {
    match bound {
        TeardownBound::GracePeriods => supervisor.shutdown().await,
        TeardownBound::Deadline(deadline) => supervisor.shutdown_by(deadline).await,
    }
}

/// Wait until no hand-off of committed changes to notification evaluation runs.
///
/// The notification workers have stopped by now, and with them the readers of
/// the queues, so a hand-off still waiting for room ends at its next send.
async fn wait_for_handoffs(handoffs: &[TaskTracker]) {
    for tracker in handoffs {
        tracker.close();
        tracker.wait().await;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn shutdown_awaits_tasks_before_transport_and_pool_closure() -> Result<(), &'static str> {
        let source = include_str!("runtime.rs");
        let task_shutdown = source
            .find("stop_supervised_tasks(&self.task_supervisor, bound).await")
            .ok_or("task shutdown call missing")?;
        let handoff_wait = source.find("wait_for_handoffs(&self.handoffs).await").ok_or("hand-off wait call missing")?;
        let transport_shutdown = source.find("self.transport.shutdown().await").ok_or("transport shutdown call missing")?;
        let hits_drain = source.find("flush.drain().await").ok_or("hit drain call missing")?;
        let pool_shutdown = source.find("self.pools.close().await").ok_or("pool shutdown call missing")?;
        assert!(task_shutdown < handoff_wait);
        assert!(handoff_wait < transport_shutdown);
        assert!(transport_shutdown < hits_drain);
        assert!(hits_drain < pool_shutdown);
        Ok(())
    }
}
