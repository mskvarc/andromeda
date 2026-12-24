//! Temporal lifecycle and query policy service.

use crate::{
    error::TemporalError,
    port::{
        captured_history::CapturedHistory,
        held_version_reader::HeldVersionReader,
        history_reader::TemporalHistoryReader,
        mutation_barrier::TemporalMutationBarrier,
        mutator::TemporalMutator,
        service_ports::TemporalServicePorts,
    },
    query_warning_reason::TemporalQueryWarningReason,
    refused_part::RefusedPart,
    remote_linked::RemoteTemporalLinkedSource,
    service_limits::TemporalServiceLimits,
    temporal_write_admission::TemporalWriteAdmission,
};
use andromeda_context_commit::committer::ContextCommitter;
use andromeda_entity::{change_notifier::ChangeNotifier, port::entity_snapshot_reader::EntitySnapshotReader};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_linked_retrieval::admission::TemporalJoin;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{
    filter::{compilation::FilterAdmission, language_targeting::LanguageTargeting},
    geo::admission::GeoQueryAdmission,
    page_reach::PageReach,
    projection::expanded_projection::ExpandedProjection,
    temporal::{
        continuation::TemporalContinuation,
        instance_page::{InstancePage, PageDirection},
        owed_instances::OwedInstances,
        window::TimeInterval,
    },
};
use andromeda_retry::retry_delay::RetryDelay;
use chrono::{DateTime, Utc};
use std::sync::Arc;
use thiserror::Error;

/// Return short IRI token from fragment or last path segment.
pub(crate) fn iri_short_name(iri: &str) -> Option<String> {
    if let Some(pos) = iri.rfind('#') {
        return Some(iri[pos + 1..].to_string());
    }
    iri.rfind('/').map(|pos| iri[pos + 1..].to_string())
}

/// Service layer for NGSI-LD Temporal Entity operations (read and write).
pub struct TemporalService {
    /// Temporal history reader selected by composition.
    pub(crate) reader: Arc<dyn TemporalHistoryReader>,
    /// The versions held of the instances other holders answered.
    pub(crate) version_reader: Arc<dyn HeldVersionReader>,
    /// Delivery barrier required before direct update and delete operations.
    pub(crate) mutation_barrier: Arc<dyn TemporalMutationBarrier>,
    /// Immediate temporal mutation capability selected by composition.
    pub(crate) mutator: Arc<dyn TemporalMutator>,
    /// What a Snapshot's branch holds while its capture goes on.
    pub(crate) captured_history: Arc<dyn CapturedHistory>,
    /// Atomic semantic write boundary used by create and append operations.
    pub(crate) writes: Arc<dyn ContextCommitter>,
    /// The current state of the Entity a Temporal Evolution write folds into.
    pub(crate) entity_snapshots: Arc<dyn EntitySnapshotReader>,
    /// The wait between two attempts of a write a concurrent writer superseded.
    pub(crate) retry_delay: Arc<dyn RetryDelay>,
    /// The clause 5.5.4 screening a created or updated evolution passes, whose
    /// budget also bounds every other temporal write, and whose JSON-LD
    /// processor every temporal operation expands and compacts with.
    pub(crate) write_admission: TemporalWriteAdmission,
    /// Raises the notifications a change a temporal write makes to current
    /// state owes, exactly as a Core write's (clause 5.8.6).
    pub(crate) notifier: Arc<ChangeNotifier>,
    /// The bounds applied to what a request may ask of the service.
    pub(crate) limits: TemporalServiceLimits,
    /// Resolution of `objectType`-annotated Linked Entities whose history this
    /// broker does not hold (clause 4.5.23.1). Absent in a composition without
    /// federation, which resolves joins purely against its own history.
    pub(crate) remote_temporal_linked: Option<Arc<dyn RemoteTemporalLinkedSource>>,
    /// Whether the temporal operations retrieve Linked Entities, which the
    /// `temporal_linked_retrieval` extension decides (clauses 5.7.3.4, 5.7.4.4).
    pub(crate) linked_retrieval: TemporalJoin,
}

/// Result of `create_or_update` operation.
#[derive(Debug)]
pub enum CreateOrUpdateResult {
    /// A new temporal entity was created, carrying the assigned entity ID.
    Created(Identifier),
    /// Attributes were appended to an existing temporal entity.
    Updated,
}

/// Result of a temporal read operation.
pub struct TemporalReadResult {
    /// The history of the entity, before it is compacted under the request
    /// context.
    pub history: TemporalHistory,
    /// Range metadata, present when the response is a partial page.
    pub range: Option<TemporalRange>,
    /// What the pages that follow this one owe each attribute of a `lastN`, by its
    /// expanded name; `None` when they owe none.
    pub owed: Option<OwedInstances>,
    /// The request's clause 4.21 projection, expanded, which narrows the
    /// members the response writes of the entity.
    pub projection: ExpandedProjection,
}

/// Neutral metadata the HTTP binding builds a temporal `Content-Range` from
/// (clause 6.3.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemporalRange {
    /// Compiled temporal interval used by the read.
    pub interval: TimeInterval,
    /// The least and most recent instants the partial response carries.
    pub observed: Option<(DateTime<Utc>, DateTime<Utc>)>,
    /// The direction the remainder of the response is paged in.
    pub direction: PageDirection,
    /// The request the client continues the response with, serving no
    /// instance of this page again; `None` when nothing of the request
    /// remains or the rest of a backward `lastN` cannot be stated.
    pub next: Option<TemporalContinuation>,
}

/// Warning collected when a per-entity temporal query step fails non-fatally.
#[derive(Debug, Error)]
#[error("{entity_id}: {reason}")]
pub struct TemporalQueryWarning {
    /// The entity that triggered the warning.
    pub entity_id: Identifier,
    /// What failed for the entity.
    #[source]
    pub reason: TemporalQueryWarningReason,
}

/// Result of a temporal query operation.
pub struct TemporalQueryResult {
    /// The histories of the entities matching the query, before they are
    /// compacted under the request context.
    pub entities: Vec<TemporalHistory>,
    /// The entities the query selected and rendered no history of, because the
    /// response renders them from the instances of every part of them once
    /// those are merged (clause 5.7.4.4); empty for a query no source
    /// contributed to.
    pub rendered_merged: Vec<Identifier>,
    /// Total entity count when the `count` option was requested.
    pub total_count: Option<i64>,
    /// Whether the matching entities continue past the page in the direction
    /// it was read (clause 5.5.9.1).
    pub reach: PageReach,
    /// Whether the page cut the history of any entity short.
    pub any_truncated: bool,
    /// Range metadata, present when the response is a partial page.
    pub range: Option<TemporalRange>,
    /// Non-fatal warnings encountered during per-entity processing.
    pub warnings: Vec<TemporalQueryWarning>,
    /// The entities whose aggregates this broker's part alone refuses, left
    /// for the merge with the parts of the Context Sources to decide; empty
    /// when no source answered the query and no value keys its groups, whose
    /// refusal is then final.
    pub refused: Vec<RefusedPart>,
    /// The instances of every attribute stream the read keeps (clause
    /// 6.3.10), which also cut a contributed entity read over its whole
    /// window once its parts are merged and narrowed.
    pub page: InstancePage,
    /// The request's clause 4.21 projection, expanded, which narrows the
    /// members the response writes of every entity.
    pub projection: ExpandedProjection,
}

impl TemporalQueryResult {
    /// The result of a query whose entities are merged with no other part, so
    /// that a refused one refuses the query.
    ///
    /// # Errors
    ///
    /// Returns the refusal of the first refused entity.
    pub(crate) fn decided_alone(mut self) -> Result<TemporalQueryResult, TemporalError> {
        let refused = self.refused.drain(..).next();
        match refused {
            Some(refused) => Err(refused.error),
            None => Ok(self),
        }
    }
}

impl TemporalService {
    /// Create a new temporal service.
    ///
    /// The reader and mutator ports decouple policy from concrete storage. The write coordinator owns atomic append composition, while the entity snapshot reader provides the current state a Temporal Evolution write folds into.
    ///
    /// `notifier` is the one the Core API notifies through, so a change to
    /// current state is notified the same way whichever API made it.
    ///
    /// `remote_temporal_linked` is the clause 4.5.23.1 half of a join that this
    /// broker's own history cannot answer. `None` confines every join to local
    /// history. `linked_retrieval` says whether the temporal operations join at
    /// all. Every operation processes JSON-LD with the engine of
    /// `write_admission`.
    #[must_use]
    pub fn new(
        ports: TemporalServicePorts,
        write_admission: TemporalWriteAdmission,
        notifier: Arc<ChangeNotifier>,
        limits: TemporalServiceLimits,
        remote_temporal_linked: Option<Arc<dyn RemoteTemporalLinkedSource>>,
        linked_retrieval: TemporalJoin,
    ) -> TemporalService {
        let TemporalServicePorts {
            entity_snapshots,
            reader,
            version_reader,
            mutation_barrier,
            mutator,
            captured_history,
            writes,
            retry_delay,
        } = ports;
        TemporalService {
            reader,
            version_reader,
            mutation_barrier,
            mutator,
            captured_history,
            writes,
            entity_snapshots,
            retry_delay,
            write_admission,
            notifier,
            limits,
            remote_temporal_linked,
            linked_retrieval,
        }
    }

    /// The JSON-LD processor every temporal operation expands and compacts
    /// with, the write admission's.
    #[must_use]
    pub const fn engine(&self) -> &JsonLdEngine {
        self.write_admission.engine()
    }

    /// The clause 5.5.4 screening a created or updated evolution passes before
    /// the operation reads or writes anything.
    #[must_use]
    pub const fn write_admission(&self) -> &TemporalWriteAdmission {
        &self.write_admission
    }

    /// Whether the temporal operations retrieve Linked Entities.
    #[must_use]
    pub const fn linked_retrieval(&self) -> TemporalJoin {
        self.linked_retrieval
    }

    /// What a temporal query's geo-query is admitted under: the limits its
    /// reference geometry stays within (clause 5.5.6) and whether a `near`
    /// distance band is served.
    #[must_use]
    pub const fn geo_admission(&self) -> GeoQueryAdmission {
        GeoQueryAdmission::new(self.write_admission.payload_budget().geometry_census_limits(), self.limits.near_band)
    }

    /// What a temporal `q`'s target languages may be and how they select
    /// languageMap keys, before a request's negotiation with the sources it
    /// reaches.
    #[must_use]
    pub const fn language_targeting(&self) -> LanguageTargeting {
        self.limits.language_targeting
    }

    /// What request validation admits a temporal `q` under: the complexity
    /// limits and the `q_target_languages` level of the broker.
    #[must_use]
    pub const fn filter_admission(&self) -> FilterAdmission {
        FilterAdmission {
            complexity: self.limits.filter_complexity,
            language_targeting: self.limits.language_targeting,
        }
    }
}
