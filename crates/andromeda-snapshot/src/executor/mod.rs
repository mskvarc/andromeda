//! Snapshot query execution for NGSI-LD clause 5.16.1.4.

/// Telling a source that pages on from one that repeats itself.
mod answered_pages;
mod attempts;
/// Settling a page of a temporal capture with what the Snapshot's branch holds of its entities.
mod branch_histories;
/// How far the capture of one snapshot temporal query is, across its passes over the sources.
mod capture_progress;
/// Where a snapshot capture reads the context it freezes.
pub mod capture_sources;
/// The states one page of a snapshot entity capture leaves in the Snapshot's branch.
mod captured_page;
/// Storing what one pass of a snapshot temporal capture settles.
mod captured_pass;
/// What a captured state keeps of what it holds.
mod captured_state;
mod drain;
/// Capturing the whole result of one snapshot entity query.
mod entity_capture;
/// Who has a part of each entity a temporal capture met.
mod entity_holders;
/// Asking the Context Sources a snapshot entity query reaches.
mod entity_source_walk;
mod execution;
/// Why a Snapshot query or its preparation is recorded as failed.
mod execution_failure;
/// Merging a capture's entities with what its sources answered, and writing the merged ones.
mod forwarded_capture;
/// Capturing a split temporal query whose filters are decided over the gathered parts of every entity.
mod gathered_capture;
/// Reading everything the Context Sources hold of the window of a query whose filters are decided over it.
mod gathered_history;
/// The Scope histories of the entities of a capture that stores its window in stretches.
mod held_scopes;
/// Histories the capture tests put in the mouth of a source or of this broker.
#[cfg(test)]
mod history_fixture;
/// Reading the instances of a captured temporal answer to the end of its window.
mod instance_walk;
/// How many instances of each attribute stream a temporal capture holds under the query's `lastN`.
mod last_n_tally;
/// Asking a source for the Scope of an entity it answered over the rest of the window alone.
mod late_scopes;
mod lease_renewal;
/// Reading one local page of a snapshot entity capture.
mod local_page;
/// The entities the entity queries of a Snapshot stored in its branch.
mod materialized_entities;
/// The `lastN` of a captured query over the merged entities.
mod merged_last_n;
/// What a page of a snapshot temporal capture stores of its entities once every part of them is together.
mod merged_page;
/// The queries and the pages the capture tests run through the reduction of a page.
#[cfg(test)]
mod page_fixture;
/// How reading or selecting one page of a snapshot entity capture ended.
mod page_outcome;
/// What the Context Sources answered an entity query, until the capture takes it.
mod pending_sources;
/// How one Snapshot query's capture ended, beside what it left in the staging branch.
mod query_capture;
/// Settling the entities several queries of a Snapshot retrieved.
mod retrieved_again;
/// What the `attrs` list of a captured split query selects by, beside the datasets the query names.
mod selecting_answers;
/// The stretch of the time axis one page of a temporal capture settles.
mod settled_stretch;
/// Reading what the Context Sources answer a captured temporal query to the end of its window.
mod source_instance_walk;
/// What the Context Sources answered of each entity and no page of the capture stored yet.
mod source_parts;
/// Every page the Context Sources answer a captured temporal query over one window, read before it is stored.
mod source_pass;
/// The failed Context Sources a Snapshot query's answer was given without.
mod source_shortfall;
/// Deciding a split temporal capture's filters over the gathered parts of the entities its sources contributed to.
mod split_verdict;
/// Capturing every query into the staging branch, starting over without one that failed after staging.
mod staged_capture;
mod status;
/// The entities the pages of a capture stored, with the types they named.
mod stored_entities;
/// Capturing the whole answer of one snapshot temporal query.
mod temporal_capture;
/// A temporal service over a store that only judges a split query's filters.
#[cfg(test)]
mod temporal_double;
/// Recording a failed temporal step of a snapshot query.
mod temporal_failure;
/// The local entities a snapshot temporal query captures, page by page.
mod temporal_local_entities;
/// Capturing one page of a snapshot temporal query's entities.
mod temporal_page_capture;
mod translation;

use crate::{
    error::SnapshotError,
    executor::{
        attempts::{PreparationClaim, PreparationEnd, QueryCounts},
        capture_sources::SnapshotCaptureSources,
        drain::DrainWorker,
        lease_renewal::LeaseRenewal,
    },
    snapshot_invariant::SnapshotInvariant,
    status::validate_preparing_transition,
    store::{SnapshotPreparationJob, preparation_jobs::PreparationJobs, snapshot_lifetime::SnapshotLifetime},
};
use andromeda_context_commit::{committer::ContextCommitter, lease_holder::LeaseHolder};
use andromeda_entity::port::entity_snapshot_reader::EntitySnapshotReader;
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::snapshot::Snapshot;
use andromeda_ngsi_ld_representation::attribute_nesting::AttributeNestingLimit;
use futures::future::BoxFuture;
use std::{sync::Arc, time::Duration};
use tracing::{debug, info, warn};

/// Executes a snapshot's typed queries and persists their frozen results.
pub struct SnapshotExecutor {
    /// The live branch and the entity, temporal and forwarding queries the
    /// captured results are read from.
    sources: SnapshotCaptureSources,
    /// Resolves each capture's staging branch, restarts it, and publishes it
    /// with its final status and execution details.
    jobs: Arc<dyn PreparationJobs>,
    /// Commits the captured entities and history into the Snapshot's branch.
    writes: Arc<dyn ContextCommitter>,
    /// Reads back the entities an earlier query of the Snapshot left in its
    /// branch.
    held_entities: Arc<dyn EntitySnapshotReader>,
    /// Entities read per local page and per forwarded source page.
    capture_page_size: u32,
    /// The deepest nesting an attribute a Context Source answered may have to
    /// be captured.
    attribute_nesting: AttributeNestingLimit,
    /// How long the claim is leased for each time the capture starts over
    /// from an empty staging branch.
    lease: Duration,
}

impl SnapshotExecutor {
    /// Creates a snapshot executor wired to the query services.
    pub fn new(
        sources: SnapshotCaptureSources,
        jobs: Arc<dyn PreparationJobs>,
        writes: Arc<dyn ContextCommitter>,
        held_entities: Arc<dyn EntitySnapshotReader>,
        capture_page_size: usize,
        attribute_nesting: AttributeNestingLimit,
        lease: Duration,
    ) -> SnapshotExecutor {
        SnapshotExecutor {
            sources,
            jobs,
            writes,
            held_entities,
            capture_page_size: u32::try_from(capture_page_size).unwrap_or(u32::MAX),
            attribute_nesting,
            lease,
        }
    }

    /// Execute all queries for a snapshot and record its final status.
    ///
    /// # Errors
    ///
    /// Returns [`SnapshotError::Internal`] when the snapshot owns no durable
    /// staging context branch or the claim was lost while the capture started
    /// over, [`SnapshotError::Validation`] when the aggregated execution status
    /// is not a permitted transition out of `preparing`, a transient store
    /// failure a query or a staging write met, and the store's own failure
    /// when emptying the staging branch or promoting the capture does not
    /// complete.
    pub async fn execute(&self, snapshot: &Snapshot, query_context: &JsonLiteral, claimed_by: LeaseHolder) -> Result<(), SnapshotError> {
        info!(snapshot_id = %snapshot.id, "Starting snapshot query execution");
        let branch = self
            .jobs
            .staging_target(&snapshot.id)
            .await?
            .ok_or_else(|| SnapshotInvariant::NoStagingTarget {
                snapshot: snapshot.id.clone(), // clone: the error owns the Snapshot it names.
            })?;
        let context = persisted_query_context(query_context);
        let aggregate = self.capture_queries(snapshot, &branch, &context, claimed_by).await?;

        let final_status = aggregate.final_status();
        debug!(snapshot_id = %snapshot.id, status = %final_status, "Snapshot query execution completed");
        validate_preparing_transition(final_status)?;

        let (query_details, temporal_query_details) = aggregate.detail_slices();
        self.jobs
            .promote_capture(&snapshot.id, claimed_by, final_status, query_details, temporal_query_details)
            .await
    }
}

/// The context a Snapshot's persisted queries run under.
///
/// The persisted context is the one the Create Snapshot request resolved, which
/// already ends with the v1.9 core context. It is read like any request context
/// all the same, so a core reference it holds of another release is processed
/// as the v1.9 core context, last (clause 4.4), rather than as the release it
/// names.
fn persisted_query_context(query_context: &JsonLiteral) -> ContextSpec {
    // clone: the spec owns the body context it processes under, and a
    // restarted preparation reads the persisted literal again.
    ContextSpec::from_body(query_context.clone())
}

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

#[cfg(test)]
mod tests {
    use crate::executor::persisted_query_context;
    use andromeda_json_literal::JsonLiteral;
    use andromeda_ngsi_ld_vocabulary::NGSI_LD_CORE_CONTEXT_URL;
    use sonic_rs::{Value, json};

    /// The context a persisted query context is processed under, as JSON.
    fn resolved(persisted: &Value) -> Value {
        let literal = JsonLiteral::admit(&persisted.to_string()).expect("an admissible context");
        let context = persisted_query_context(&literal);
        sonic_rs::from_str(context.resolved_context().text()).expect("JSON")
    }

    /// Clause 4.4: a persisted context naming an older core context is
    /// processed as the v1.9 core context, last, like any request context.
    #[test]
    fn a_persisted_older_core_reference_is_processed_as_the_current_core_context_last() {
        let persisted = json!([
            "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.6.jsonld",
            "https://example.com/user.jsonld"
        ]);

        pretty_assertions::assert_eq!(
            resolved(&persisted),
            json!(["https://example.com/user.jsonld", NGSI_LD_CORE_CONTEXT_URL.as_str()])
        );
    }

    /// The context the Create Snapshot request persisted already ends with the
    /// v1.9 core context, and is processed unchanged.
    #[test]
    fn a_persisted_context_ending_with_the_current_core_context_is_processed_unchanged() {
        let persisted = json!(["https://example.com/user.jsonld", NGSI_LD_CORE_CONTEXT_URL.as_str()]);

        pretty_assertions::assert_eq!(resolved(&persisted), persisted);
    }
}
