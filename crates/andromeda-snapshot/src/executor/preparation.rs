//! Executing the Snapshots that wait for their preparation, a bounded number at once.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        attempts::{PreparationClaim, PreparationEnd, QueryCounts},
        capture_sources::SnapshotCaptureSources,
        drain::DrainWorker,
        lease_renewal::LeaseRenewal,
    },
    store::{SnapshotPreparationJob, preparation_jobs::PreparationJobs, snapshot_lifetime::SnapshotLifetime},
};
use andromeda_context_commit::{committer::ContextCommitter, lease_holder::LeaseHolder};
use andromeda_entity::port::entity_snapshot_reader::EntitySnapshotReader;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_representation::attribute_nesting::AttributeNestingLimit;
use futures::future::BoxFuture;
use std::{sync::Arc, time::Duration};
use tracing::{info, warn};

/// Outcome of one bounded preparation sweep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnapshotPreparationOutcome {
    /// No snapshot is waiting for preparation.
    Idle,
    /// One or more preparing snapshots were completed.
    Prepared {
        /// Number completed during this bounded pass.
        count: usize,
    },
}

impl SnapshotPreparationOutcome {
    /// The outcome of a pass that moved `count` preparations out of
    /// `preparing`.
    const fn of(count: usize) -> SnapshotPreparationOutcome {
        match count {
            0 => SnapshotPreparationOutcome::Idle,
            count => SnapshotPreparationOutcome::Prepared { count },
        }
    }
}

/// Bounded operation that executes the next persisted preparing snapshot.
pub struct SnapshotPreparation {
    /// Claims, renews, releases and promotes preparations.
    jobs: Arc<dyn PreparationJobs>,
    /// Enforces the tenant quotas after each preparation ends.
    lifetime: Arc<dyn SnapshotLifetime>,
    /// Runs the queries of each claimed preparation that is not a clone.
    executor: SnapshotExecutor,
    /// Preparations claimed per round, at least one.
    max_per_pass: usize,
    /// The lease holder every claim of this preparation is taken as.
    worker_id: LeaseHolder,
    /// How long a claim lasts before it is renewed or another worker takes it.
    lease_duration: Duration,
    /// Snapshots a tenant may keep, `None` for no limit.
    tenant_count_quota: Option<usize>,
    /// Materialized bytes a tenant's Snapshots may hold, `None` for no limit.
    tenant_byte_quota: Option<u64>,
}

/// Bounded execution and resource policies for Snapshot preparation.
#[derive(Clone, Copy, Debug)]
pub struct SnapshotPreparationConfig {
    /// Maximum source page size used during capture.
    pub capture_page_size: usize,
    /// Maximum preparations executed concurrently by one worker pass.
    pub max_per_pass: usize,
    /// Renewable durable-claim lifetime.
    pub lease_duration: Duration,
    /// Optional per-tenant Snapshot count quota.
    pub tenant_count_quota: Option<usize>,
    /// Optional per-tenant Snapshot byte quota.
    pub tenant_byte_quota: Option<u64>,
    /// The deepest nesting an attribute a Context Source answered may have to
    /// be captured; the one every write is held to.
    pub attribute_nesting: AttributeNestingLimit,
}

impl SnapshotPreparation {
    /// Construct preparation from focused policy ports and query operations.
    pub fn new(
        sources: SnapshotCaptureSources,
        jobs: Arc<dyn PreparationJobs>,
        lifetime: Arc<dyn SnapshotLifetime>,
        writes: Arc<dyn ContextCommitter>,
        held_entities: Arc<dyn EntitySnapshotReader>,
        config: SnapshotPreparationConfig,
    ) -> SnapshotPreparation {
        SnapshotPreparation {
            executor: SnapshotExecutor::new(
                sources,
                Arc::clone(&jobs),
                writes,
                held_entities,
                config.capture_page_size,
                config.attribute_nesting,
                config.lease_duration,
            ),
            jobs,
            lifetime,
            max_per_pass: config.max_per_pass.max(1),
            worker_id: LeaseHolder::mint(),
            lease_duration: config.lease_duration,
            tenant_count_quota: config.tenant_count_quota,
            tenant_byte_quota: config.tenant_byte_quota,
        }
    }

    /// Execute every claimable preparation, in rounds of at most the
    /// configured concurrency.
    ///
    /// Each claimed preparation ends in a terminal status within this pass: a
    /// transient failure restarts it promptly under the same claim, and one
    /// that persists records `failure` (clause 5.16.1.4). Only a preparation
    /// whose terminal status cannot be recorded at all gives its claim up, so
    /// the next pass of any worker takes it without waiting out the lease. A
    /// clone whose source this pass ended is claimed in a later round of the
    /// same pass (clause 5.16.2.4).
    ///
    /// # Errors
    ///
    /// Returns [`SnapshotError::Internal`] when the configured lease duration
    /// cannot be turned into a wall-clock deadline, and the store's own failure
    /// when claiming a preparing snapshot does not complete and the pass moved
    /// no preparation on, the ones it claimed before that failure included.
    pub async fn execute(&self) -> Result<SnapshotPreparationOutcome, SnapshotError> {
        // Boxed: one capture drives the whole query pipeline, so its future is far
        // too large to hold inline for every buffered job of a round.
        let count = self.drain_worker().drain(|job| Box::pin(self.prepare(job))).await?;
        Ok(SnapshotPreparationOutcome::of(count))
    }

    /// Prepare the Snapshot `id` a request just created, then every other
    /// claimable preparation, as [`SnapshotPreparation::execute`] does.
    ///
    /// Clause 5.16.1.4 executes a Snapshot's queries on its creation, so the
    /// created Snapshot is claimed by its identifier, waiting out a brief hold
    /// on its row rather than passing over it.
    ///
    /// # Errors
    ///
    /// As [`SnapshotPreparation::execute`].
    pub async fn execute_created(&self, id: &Identifier) -> Result<SnapshotPreparationOutcome, SnapshotError> {
        let count = self.drain_worker().drain_created(id, |job| Box::pin(self.prepare(job))).await?;
        Ok(SnapshotPreparationOutcome::of(count))
    }

    /// The worker a pass drains claimable preparations as.
    fn drain_worker(&self) -> DrainWorker<'_> {
        DrainWorker {
            jobs: self.jobs.as_ref(),
            worker: self.worker_id,
            lease: self.lease_duration,
            max_per_round: self.max_per_pass,
        }
    }

    /// Drive one claimed job to its end, then enforce the tenant quotas a
    /// terminal status may have pushed past; `None` when its terminal status
    /// could not be recorded and its claim was given back.
    async fn prepare(&self, job: SnapshotPreparationJob) -> Option<PreparationEnd> {
        let identifier = &job.snapshot.id;
        match self.execute_with_lease_renewal(&job).await {
            Ok(end @ (PreparationEnd::Completed | PreparationEnd::Failed)) => {
                if let Err(error) = self.lifetime.enforce_quotas(self.tenant_count_quota, self.tenant_byte_quota).await {
                    warn!(snapshot_id = %identifier, %error, "Snapshot quota enforcement after preparation failed");
                }
                Some(end)
            }
            Ok(PreparationEnd::ClaimLost) => {
                info!(snapshot_id = %identifier, "Snapshot preparation claim was taken over or the Snapshot is gone; leaving its outcome to its holder");
                Some(PreparationEnd::ClaimLost)
            }
            Err(error) => {
                warn!(snapshot_id = %identifier, %error, "Snapshot preparation could not record a terminal status; releasing its claim");
                if let Err(error) = self.jobs.release_preparation(identifier, self.worker_id).await {
                    warn!(snapshot_id = %identifier, %error, "Snapshot preparation claim could not be released; it is reclaimable once its lease expires");
                }
                None
            }
        }
    }

    /// Execute one claimed job while periodically extending this replica's durable claim.
    async fn execute_with_lease_renewal(&self, job: &SnapshotPreparationJob) -> Result<PreparationEnd, SnapshotError> {
        let claim = PreparationClaim {
            jobs: self.jobs.as_ref(),
            id: &job.snapshot.id,
            worker: self.worker_id,
            lease: self.lease_duration,
            queries: QueryCounts::of(job),
        };
        let renewal = LeaseRenewal {
            jobs: self.jobs.as_ref(),
            id: &job.snapshot.id,
            worker: self.worker_id,
            lease: self.lease_duration,
        };
        renewal.drive(claim.run(|| self.attempt(job))).await
    }

    /// One attempt at a claimed job: clone its source into it, or capture its
    /// queries. Boxed: the capture drives the whole query pipeline, so its
    /// future is far too large to hold inline in the retry loop.
    fn attempt<'a>(&'a self, job: &'a SnapshotPreparationJob) -> BoxFuture<'a, Result<(), SnapshotError>> {
        match &job.clone_source_id {
            Some(source_id) => self.jobs.promote_clone(source_id, &job.snapshot.id, self.worker_id),
            None => Box::pin(self.executor.execute(&job.snapshot, &job.query_context, self.worker_id)),
        }
    }
}
