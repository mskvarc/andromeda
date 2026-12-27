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
/// Reading a source that disregards the datasets of a query to the end before anything is stored.
mod disregarded_datasets;
mod drain;
/// Capturing the whole result of one snapshot entity query.
mod entity_capture;
/// A broker and its sources for the tests of the capture of an entity query.
#[cfg(test)]
mod entity_capture_double;
/// Who has a part of each entity a temporal capture met.
mod entity_holders;
/// Selecting the entities a page of a snapshot entity capture gathered and storing them.
mod entity_page_capture;
/// Asking the Context Sources a snapshot entity query reaches.
mod entity_source_walk;
mod execution;
/// Why a Snapshot query or its preparation is recorded as failed.
mod execution_failure;
/// Reading the Context Sources of a filtered query past their first answer.
mod filtered_histories;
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
/// The versions of an instance held in other datasets than the ones a query names.
mod left_out_versions;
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
/// Which sources answered each instance of a page of a temporal capture.
mod page_holders;
/// How reading or selecting one page of a snapshot entity capture ended.
mod page_outcome;
/// What the Context Sources answered an entity query, until the capture takes it.
mod pending_sources;
/// Executing the Snapshots that wait for their preparation.
pub mod preparation;
/// How one Snapshot query's capture ended, beside what it left in the staging branch.
mod query_capture;
/// Reading on what the sources of a temporal capture cut short.
mod resumed_capture;
/// Settling the entities several queries of a Snapshot retrieved.
mod retrieved_again;
/// The Scopes this broker holds of the entities a capture has from Context Sources alone.
mod scopes_held_here;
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
    executor::capture_sources::SnapshotCaptureSources,
    snapshot_invariant::SnapshotInvariant,
    status::validate_preparing_transition,
    store::preparation_jobs::PreparationJobs,
};
use andromeda_context_commit::{committer::ContextCommitter, lease_holder::LeaseHolder};
use andromeda_entity::port::entity_snapshot_reader::EntitySnapshotReader;
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_model::snapshot::Snapshot;
use andromeda_ngsi_ld_representation::attribute_nesting::AttributeNestingLimit;
use std::{sync::Arc, time::Duration};
use tracing::{debug, info};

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
