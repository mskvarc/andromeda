//! Capturing one page of a snapshot temporal query's entities (clause
//! 5.16.1.4).
//!
//! What the sources answered of the page's entities is merged with the
//! instances held here, which are read page after page to the end of their
//! window (clause 6.3.10), each stored in the Snapshot's branch as it is read.
//!
//! A split query's filters are decided over the gathered parts of the entities a
//! source contributed to (clause 5.7.4.4). Every read exempts those entities from
//! the filters, and reads what is held here of them over the whole window at
//! once: `lastN` counts the instances the filters leave of the merged entity, so
//! the part held here is held to neither it nor a page.
//!
//! Under `lastN` each holder of any other entity is held to it apart, which
//! bounds what is read, and the merged entity is held to it last. Its instances
//! settle from the most recent end: a page stores those of the stretch every
//! holder was read for, and leaves the older ones to the next.
//!
//! Without `lastN` the pages of an entity a source answered settle their
//! stretches from the oldest end in the same way. A source can answer an instance
//! without its `instanceId` (clause 4.5.7), and it is told by what it holds and
//! the instant it stands at, so the parts of one instant are merged on one page
//! whichever holder has what.
//!
//! Two holders can have one instance in two versions, or have recorded it at two
//! instants, and different pages then hold the two. The later page is settled with
//! what the Snapshot's branch holds, wherever the order of the pages doesn't
//! settle it.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        branch_histories::{BranchHistories, SettledDocument},
        capture_progress::{CaptureProgress, LocalRest, SettledHere},
        captured_pass::CapturePass,
        execution_failure::ExecutionFailure,
        instance_walk::InstanceWalk,
        merged_page::{PageParts, PageSelection, ReducedPage, reduced_page},
        status::{failure_detail, success_detail},
        temporal_capture::{TemporalCapture, capture_refused},
        temporal_failure::{TemporalStep, temporal_failure},
    },
};
use andromeda_context_space::snapshot_target::SnapshotTarget;
use andromeda_federation::{
    outcome::ForwardedTemporalEntities,
    temporal_result::{emptied_at_a_source, listed_without_data},
};
use andromeda_ngsi_ld_entity::history::captured_state::CapturedState;
use andromeda_ngsi_ld_lexicon::{capture_mark::CaptureMark, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    snapshot::{ExecutionResultDetails, ExecutionResultStatus},
    temporal::{temporal_document::held_versions::HeldVersions, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    page_window::{PageStart, PageWindow},
    projection::expanded_projection::ExpandedProjection,
    temporal::contributed_entities::ContributedEntities,
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    error::TemporalError,
    query_reading::QueryReading,
    service::{TemporalQueryResult, TemporalRange},
};
use thiserror::Error;
use tracing::{error, warn};

/// Why one page of the local instances is not captured.
#[derive(Debug, Error)]
enum LocalReadFailure {
    /// A matching entity's stored history does not read back, so a capture
    /// without it would not be the result of the query.
    #[error("the stored history of the entity {0} does not read back")]
    Unreadable(Identifier),
    /// The read itself failed.
    #[error(transparent)]
    Read(#[from] TemporalError),
}

/// One page of a capture: its entities, and how far the parts held here of them
/// are read.
#[derive(Debug)]
pub(super) struct CapturePage {
    /// The entities, whose parts held here one read reads alike.
    pub(super) entity_ids: Vec<Identifier>,
    /// How far this broker's own instances of them are read, `None` where it
    /// holds nothing the page is to store.
    pub(super) held_here: Option<InstanceWalk>,
}

/// How reading a page of the instances held here ended.
enum PageHere {
    /// The page is read.
    Read {
        /// What the pass stores of it.
        here: SettledHere,
        /// The members the query keeps of each entity.
        projection: ExpandedProjection,
    },
    /// The query's failure.
    Ended(ExecutionResultDetails),
}

impl SnapshotExecutor {
    /// Capture `page` of `pass`: what the sources answered of its entities, as
    /// `progress` holds it, merged with the instances held here, page after page
    /// until everything the pass settles is stored. A page whose part held here
    /// reaches further is left in `progress` for the next pass.
    ///
    /// Returns the query's failure, or `None` once the page is stored.
    pub(super) async fn capture_temporal_page(
        &self,
        capture: &TemporalCapture<'_>,
        pass: CapturePass<'_>,
        page: CapturePage,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let CapturePage { entity_ids, mut held_here } = page;
        let contributed = pass.verdict.contributed_among(&entity_ids);
        // clone: the page's instances are read by a narrowed copy of the query while its identifier pages read the query as asked
        let mut narrowed = pass.params.clone();
        narrowed.select_only(entity_ids.clone()); // clone: the parts the sources answered are taken by the same identifiers
        let answered = progress.parts.of(&entity_ids).chain(progress.selecting.of(&entity_ids));
        // The list selects over the window of the query, which a pass reads the rest of.
        let mut selected = match self.sources.temporal.selected_by_a_part(answered, capture.params, capture.context).await {
            Ok(selected) => selected,
            Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
        };
        // clone: the identifiers outlive the parts, which the pages of the walk take
        selected.extend(listed_without_data(progress.parts.of(&entity_ids), capture.params, capture.split).cloned());
        let rest = loop {
            let (here, projection) = match self
                .next_page_here(capture, pass, (&mut narrowed, &contributed), (&entity_ids, held_here.as_mut()), progress)
                .await?
            {
                PageHere::Read { here, projection } => (here, projection),
                PageHere::Ended(failure) => return Ok(Some(failure)),
            };
            // clone: the local histories move into the merge `attrs` is applied after
            selected.extend(here.histories.iter().filter_map(TemporalHistory::id).cloned());
            let answered = progress.parts.take(&entity_ids, here.settled);
            let beside = match pass.verdict.versions() {
                Some(_) => HeldVersions::default(),
                None => match self.versions_beside(capture, &answered, progress).await {
                    Ok(versions) => versions,
                    Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
                },
            };
            let parts = PageParts {
                held_here: here.histories,
                answered,
                emptied: emptied_at_a_source(pass.params, capture.split),
                versions: Some(pass.verdict.versions().unwrap_or(&beside)),
            };
            let selection = PageSelection {
                selected: &selected,
                projection: &projection,
            };
            let others = progress.others(pass);
            let documents = match reduced_page(&self.sources.temporal, capture, pass, parts, selection, others).await? {
                ReducedPage::Stored(documents) => documents,
                ReducedPage::Ended(failure) => return Ok(Some(failure)),
            };
            if let Some(failure) = self.store_captured(capture, documents, progress).await? {
                return Ok(Some(failure));
            }
            if here.rest != LocalRest::NextPage {
                break here.rest;
            }
        };
        progress.forget_pages(pass, &entity_ids);
        if let Some(scopes) = progress.scopes.take_of_page()
            && let Some(failure) = self.capture_scopes(capture, scopes, progress).await?
        {
            return Ok(Some(failure));
        }
        if rest == LocalRest::LaterPass {
            progress.read_on.push(CapturePage { entity_ids, held_here });
        }
        Ok(None)
    }

    /// The versions held here of the instances `answered`, what the sources answered
    /// of the entities of a page, where the part read here may lack one. They are
    /// looked for over the whole window of the query, whatever of it a pass stores.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when they cannot be read.
    async fn versions_beside(
        &self,
        capture: &TemporalCapture<'_>,
        answered: &[ForwardedTemporalEntities],
        progress: &CaptureProgress,
    ) -> Result<HeldVersions, TemporalError> {
        let of_a_part_here = answered
            .iter()
            .flat_map(|answer| &answer.entities)
            .filter_map(TemporalHistory::instances)
            .filter(|part| part.id().is_some_and(|entity_id| progress.is_held_here(entity_id)));
        let temporal = &self.sources.temporal;
        let reading = QueryReading {
            context: capture.context,
            language_targeting: temporal.language_targeting(),
        };
        temporal
            .versions_beside_the_part(&self.sources.live_target, capture.params, reading, of_a_part_here)
            .await
    }

    /// The next page of the instances held here of `entity_ids` that `walk` is at,
    /// as far as `pass` settles them, none without a walk: `narrowed` is the query
    /// for those entities, whose filters do not hold `contributed`.
    ///
    /// # Errors
    ///
    /// Returns a transient failure the read met, on which the preparation
    /// restarts.
    async fn next_page_here(
        &self,
        capture: &TemporalCapture<'_>,
        pass: CapturePass<'_>,
        (narrowed, contributed): (&mut AdmittedTemporalRequest, &ContributedEntities),
        (entity_ids, walk): (&[Identifier], Option<&mut InstanceWalk>),
        progress: &mut CaptureProgress,
    ) -> Result<PageHere, SnapshotError> {
        let Some(walk) = walk else {
            return match self.sources.temporal.request_projection(pass.params, capture.context).await {
                Ok(projection) => Ok(PageHere::Read {
                    here: SettledHere::none(pass.settled),
                    projection,
                }),
                Err(error) => temporal_failure(error, TemporalStep::Query).map(PageHere::Ended),
            };
        };
        narrowed.read_on_over(walk.interval());
        let (local, range, projection) = match self.local_instances(narrowed, contributed, capture).await {
            Ok(page) => page,
            Err(LocalReadFailure::Unreadable(id)) => {
                return Ok(PageHere::Ended(failure_detail(ExecutionFailure::UnreadableEntity { id: &id }.problem())));
            }
            Err(LocalReadFailure::Read(error)) => {
                warn!(snapshot_id = %capture.snapshot_id, query_index = capture.index, error = %error, "Snapshot temporal query failed");
                return temporal_failure(error, TemporalStep::Query).map(PageHere::Ended);
            }
        };
        Ok(match progress.settle_here(walk, pass, entity_ids, local, range.as_ref()) {
            Ok(here) => PageHere::Read { here, projection },
            Err(refusal) => PageHere::Ended(capture_refused(capture, &ExecutionFailure::LocalWalkRefused(refusal))),
        })
    }

    /// Store `documents`, a page of the capture, in the Snapshot's branch, and
    /// count their entities.
    ///
    /// Returns the query's failure, or `None` once they are stored.
    pub(super) async fn store_captured(
        &self,
        capture: &TemporalCapture<'_>,
        documents: Vec<SettledDocument>,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        // clone: the query counts the entities after the page is stored
        progress.captured.extend(documents.iter().filter_map(|settled| settled.document.id()).cloned());
        let detail = self.persist_temporal_results(capture, documents, &mut progress.histories).await?;
        Ok((detail.result_status == ExecutionResultStatus::Failure).then_some(detail))
    }

    /// One page of the instances of the local entities `narrowed` lists, and
    /// the range a partial page ends at, beside the query's projection; the
    /// filters do not hold `contributed`.
    ///
    /// An entity left out because its history does not read back fails the read:
    /// the capture would not be the result of the query.
    ///
    /// The read is boxed: it is the largest future of the capture loop, which
    /// would otherwise carry it inline across every await.
    async fn local_instances(
        &self,
        narrowed: &AdmittedTemporalRequest,
        contributed: &ContributedEntities,
        capture: &TemporalCapture<'_>,
    ) -> Result<(Vec<TemporalHistory>, Option<TemporalRange>, ExpandedProjection), LocalReadFailure> {
        let window = PageWindow {
            limit: self.capture_page_size,
            start: PageStart::Cursor(None),
        };
        let TemporalQueryResult {
            entities,
            range,
            warnings,
            projection,
            ..
        } = Box::pin(self.sources.temporal.query(
            &self.sources.live_target,
            narrowed,
            &window,
            CountPolicy::Omit,
            QueryReading {
                context: capture.context,
                language_targeting: self.sources.temporal.language_targeting(),
            },
            // clone: every read of the page's instances is made under the same exemption
            contributed.clone(),
        ))
        .await?;
        match warnings.into_iter().next() {
            Some(unread) => Err(LocalReadFailure::Unreadable(unread.entity_id)),
            None => Ok((entities, range, projection)),
        }
    }

    /// Write captured temporal evolutions into the Snapshot's branch.
    ///
    /// The evolutions arrive in the expanded form, whatever context the query
    /// was spelled in, so what is stored is what clause 5.16.1.4 says to store.
    /// An instance no holder named is stored under an identifier of the mark of
    /// `histories`, which say what the current state of an entity is made of.
    async fn persist_temporal_results(
        &self,
        capture: &TemporalCapture<'_>,
        documents: Vec<SettledDocument>,
        histories: &mut BranchHistories,
    ) -> Result<ExecutionResultDetails, SnapshotError> {
        let stored = documents.len();
        for settled in documents {
            let state = histories.state_beside(&settled.document);
            if let Err(error) = self.persist_evolution(capture.branch, settled, state, histories.mark()).await {
                error!(snapshot_id = %capture.snapshot_id, query_index = capture.index, error = %error, "Failed to materialize temporal Snapshot results");
                return temporal_failure(error, TemporalStep::Store);
            }
        }
        Ok(success_detail(stored))
    }

    /// Write one captured evolution into `branch`, once the instances it stores
    /// under another identifier left it. A Snapshot is read only when its capture
    /// ended, so no reader meets the branch between the two.
    async fn persist_evolution(&self, branch: &SnapshotTarget, settled: SettledDocument, state: CapturedState, mark: CaptureMark) -> Result<(), TemporalError> {
        let SettledDocument { document, renamed } = settled;
        let temporal = &self.sources.temporal;
        if let Some(entity_id) = document.id().filter(|_| !renamed.is_empty()) {
            temporal.remove_staged_instances(branch, entity_id, &renamed).await?;
        }
        temporal.record_captured_history(branch, document, state, mark).await?;
        Ok(())
    }
}
