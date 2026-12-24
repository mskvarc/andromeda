//! Storing what one pass of a snapshot temporal capture settles (clauses
//! 5.7.4.4 and 5.16.1.4).
//!
//! A pass takes the entities held here page by page, each page with what the
//! sources answered of its entities, and then those the sources alone hold, so
//! every part the pass has of an entity is merged before any of it is stored.
//! The Scopes the passes held apart follow the last one.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        branch_histories::SettledDocument,
        capture_progress::CaptureProgress,
        held_scopes::{HeldScopes, ScopeParts},
        instance_walk::InstanceWalk,
        merged_page::{OtherPages, PageParts, PageSelection, ReducedPage, reduced_page},
        settled_stretch::SettledStretch,
        split_verdict::SplitVerdict,
        stored_entities::StoredEntities,
        temporal_capture::TemporalCapture,
        temporal_failure::{TemporalStep, temporal_failure},
        temporal_local_entities::LocalEntities,
        temporal_page_capture::CapturePage,
    },
};
use andromeda_federation::temporal_result::{emptied_at_a_source, listed_without_data};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::{snapshot::ExecutionResultDetails, temporal::temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{
    projection::expanded_projection_term::ExpandedProjectionTerm,
    temporal::{emptied_entity::EmptiedEntity, window::TimeInterval},
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use std::mem;
use tracing::warn;

/// One pass of a capture: the request it stands for, over the pass's own
/// window, and how much of the window it settles.
#[derive(Clone, Copy)]
pub(super) struct CapturePass<'p> {
    /// The query over the pass's window.
    pub(super) params: &'p AdmittedTemporalRequest,
    /// The pass's window.
    pub(super) interval: TimeInterval,
    /// What of the window the pass stores.
    pub(super) settled: SettledStretch,
    /// What was decided of the split filters over its entities.
    pub(super) verdict: &'p SplitVerdict,
}

impl<'p> CapturePass<'p> {
    /// The one pass over everything the sources and this broker hold of the
    /// window of `capture`, `verdict` saying what was decided of its split
    /// filters.
    pub(super) fn whole(capture: &TemporalCapture<'p>, verdict: &'p SplitVerdict) -> CapturePass<'p> {
        CapturePass {
            params: capture.params,
            interval: capture.interval,
            settled: SettledStretch::whole(capture.timeproperty()),
            verdict,
        }
    }

    /// The Temporal Property the pages follow, `None` where they are stored in the
    /// order of `observedAt`, so that of two versions of an instance the later page
    /// brings the current one (clause 4.5.5.3).
    pub(super) fn unsettled_on(self) -> Option<TimeProp> {
        let timeproperty = self.params.timeproperty_or_default();
        (self.params.last_n.is_some() || timeproperty != TimeProp::Observed).then_some(timeproperty)
    }
}

impl SnapshotExecutor {
    /// Capture the stretch `pass` settles of the pages of entities an earlier
    /// pass left a part held here of to it.
    ///
    /// Each is read on from the page of instances that pass ended in, over the
    /// window that page was read over. A values filter, a geoquery or a Scope
    /// query selects an entity by the window of the query, whatever of it a page
    /// reads, so the reads select what they would in one pass.
    ///
    /// Returns the query's failure, or `None` once they are stored.
    pub(super) async fn capture_read_on(
        &self,
        capture: &TemporalCapture<'_>,
        pass: CapturePass<'_>,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        for page in mem::take(&mut progress.read_on) {
            if let Some(failure) = self.capture_temporal_page(capture, pass, page, progress).await? {
                return Ok(Some(failure));
            }
        }
        Ok(None)
    }

    /// Capture the entities `held_here`, page by page, each page with what the
    /// sources answered of its entities, those the filters were decided over here
    /// apart from the others.
    ///
    /// Returns the query's failure, or `None` once every page is stored.
    pub(super) async fn capture_held_here(
        &self,
        capture: &TemporalCapture<'_>,
        pass: CapturePass<'_>,
        mut held_here: LocalEntities,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        loop {
            let page = match self.next_local_page(capture, &mut held_here, pass.verdict.contributed()).await {
                Ok(page) => page,
                Err(error) => {
                    warn!(snapshot_id = %capture.snapshot_id, query_index = capture.index, error = %error, "Snapshot temporal query failed");
                    return temporal_failure(error, TemporalStep::Query).map(Some);
                }
            };
            let continues = held_here.continues_after(&page, self.capture_page_size);
            for entity_ids in pass.verdict.read_alike(page) {
                // Each holder is held to `lastN` apart, but for the part here of
                // an entity whose filters are decided over the gathered parts.
                let held_to = capture.params.last_n.filter(|_| pass.verdict.contributed_among(&entity_ids).is_empty());
                let page = CapturePage {
                    entity_ids,
                    held_here: Some(InstanceWalk::new(capture.interval, capture.timeproperty(), held_to)),
                };
                if let Some(failure) = self.capture_temporal_page(capture, pass, page, progress).await? {
                    return Ok(Some(failure));
                }
            }
            if !continues {
                return Ok(None);
            }
        }
    }

    /// Capture the Scopes held apart in `scopes`, every source being read to the
    /// end of the window.
    ///
    /// An entity left no Scope is stored only where no page stored it. One no source
    /// answered a Scope of takes the one held here where a page stored it, or left it out
    /// because the lists of the query keep nothing else of it.
    ///
    /// Returns the query's failure, or `None` once they are stored.
    pub(super) async fn capture_scopes(
        &self,
        capture: &TemporalCapture<'_>,
        mut scopes: HeldScopes,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let temporal = &self.sources.temporal;
        let projection = match temporal.request_projection(capture.params, capture.context).await {
            Ok(projection) => projection,
            Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
        };
        // The Scope held here can be the one member the lists keep of an entity.
        let scope_alone = !projection.keeps(&ExpandedProjectionTerm::Id) && !projection.keeps(&ExpandedProjectionTerm::Type);
        let emptied = emptied_at_a_source(capture.params, capture.split);
        let verdict = SplitVerdict::default();
        let entities: Vec<Identifier> = scopes.entities().cloned().collect(); // clone: a page takes the Scopes of the entities it names
        for entity_ids in entities.chunks(self.capture_page_size.max(1) as usize) {
            let parts = scopes.take(entity_ids, emptied);
            let with_a_scope = parts.with_a_scope();
            let ScopeParts { held_here, answered } = parts;
            let answered_parts = || {
                let entities = answered.iter().flat_map(|answer| &answer.entities);
                entities.filter(|entity| entity.instance_count() > 0)
            };
            let selecting = answered_parts().chain(progress.selecting.of(entity_ids));
            let mut selected = match temporal.selected_by_a_part(selecting, capture.params, capture.context).await {
                Ok(selected) => selected,
                Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
            };
            let captured = entity_ids.iter().filter(|entity_id| progress.captured.contains(*entity_id));
            let selected_here = held_here.iter().filter_map(TemporalHistory::id).chain(captured);
            // clone: the identifiers outlive the parts, which the merge takes
            selected.extend(
                listed_without_data(answered_parts(), capture.params, capture.split)
                    .chain(selected_here)
                    .cloned(),
            );
            let parts = PageParts {
                held_here,
                answered,
                emptied: EmptiedEntity::Answered,
                // A Scope event has no `instanceId` (clause 4.5.6).
                versions: None,
            };
            let selection = PageSelection {
                selected: &selected,
                projection: &projection,
            };
            let whole = CapturePass::whole(capture, &verdict);
            let others = OtherPages {
                last_n: None,
                entities: &mut StoredEntities::default(),
                ..progress.others(whole)
            };
            let mut documents = match reduced_page(temporal, capture, whole, parts, selection, others).await? {
                ReducedPage::Stored(documents) => documents,
                ReducedPage::Ended(failure) => return Ok(Some(failure)),
            };
            documents.retain(|SettledDocument { document, .. }| {
                let left_a_scope = document.instance_count() > 0;
                let stored = document.id().is_some_and(|entity_id| progress.captured.contains(entity_id));
                if document.id().is_none_or(|entity_id| with_a_scope.contains(entity_id)) {
                    left_a_scope || !stored
                } else {
                    left_a_scope && (stored || scope_alone)
                }
            });
            if let Some(failure) = self.store_captured(capture, documents, progress).await? {
                return Ok(Some(failure));
            }
        }
        Ok(None)
    }

    /// Capture the entities the `attrs` of the query selects and no pass held
    /// anything of: those the sources hold in other datasets than the named ones
    /// (clause 5.7.4.4).
    ///
    /// Returns the query's failure, or `None` once they are stored.
    pub(super) async fn capture_selected_alone(
        &self,
        capture: &TemporalCapture<'_>,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        progress.selecting.forget(&progress.captured);
        progress.parts = mem::take(&mut progress.selecting);
        self.capture_held_elsewhere(capture, CapturePass::whole(capture, &SplitVerdict::default()), progress)
            .await
    }

    /// Capture what the sources answered of the entities no page of the pass
    /// took a part of.
    ///
    /// Returns the query's failure, or `None` once they are stored.
    pub(super) async fn capture_held_elsewhere(
        &self,
        capture: &TemporalCapture<'_>,
        pass: CapturePass<'_>,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let rest: Vec<Identifier> = progress.parts.entities().cloned().collect(); // clone: a page takes the parts it names the entities of
        for page in rest.chunks(self.capture_page_size.max(1) as usize) {
            let page = CapturePage {
                entity_ids: page.to_vec(),
                held_here: None,
            };
            if let Some(failure) = self.capture_temporal_page(capture, pass, page, progress).await? {
                return Ok(Some(failure));
            }
        }
        Ok(None)
    }
}
