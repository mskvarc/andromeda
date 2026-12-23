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
//! Two holders can have one instance in two versions, which different pages then
//! hold. Under `lastN` every version stored is remembered while a page may
//! follow, no more than `lastN` of each Attribute of an entity. Without it the
//! first page of what is held here stores everything the sources answered of the
//! stretch the pass settles, and its versions are remembered for the other pages
//! of the pass. The order of the stretches decides between two passes.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        capture_progress::{CaptureProgress, LocalRest, SettledHere},
        captured_pass::CapturePass,
        earlier_observations::EarlierObservations,
        execution_failure::ExecutionFailure,
        instance_walk::InstanceWalk,
        merged_page::{OtherPages, PageParts, PageSelection, ReducedPage, reduced_page},
        status::{failure_detail, success_detail},
        stored_versions::LaterVersions,
        temporal_capture::{TemporalCapture, capture_refused},
        temporal_failure::{TemporalStep, temporal_failure},
    },
};
use andromeda_federation::temporal_result::{emptied_at_a_source, listed_without_data};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    snapshot::{ExecutionResultDetails, ExecutionResultStatus},
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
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
use std::collections::HashSet;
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
        // clone: the later pages still tell which entities a source answered
        let mut shared: HashSet<Identifier> = progress.parts.of(&entity_ids).filter_map(TemporalHistory::id).cloned().collect();
        let mut observed = EarlierObservations::default();
        let rest = loop {
            let (here, projection) = match self
                .next_page_here(capture, pass, (&mut narrowed, &contributed), held_here.as_mut(), progress)
                .await?
            {
                PageHere::Read { here, projection } => (here, projection),
                PageHere::Ended(failure) => return Ok(Some(failure)),
            };
            // clone: the local histories move into the merge `attrs` is applied after
            selected.extend(here.histories.iter().filter_map(TemporalHistory::id).cloned());
            let parts = PageParts {
                held_here: here.histories,
                answered: progress.parts.take(&entity_ids, here.settled),
                emptied: emptied_at_a_source(pass.params, capture.split),
            };
            let selection = PageSelection {
                selected: &selected,
                projection: &projection,
            };
            let others = OtherPages {
                later: if progress.last_n.is_some() && !pass.settled.is_whole() {
                    LaterVersions::OfEvery
                } else if here.rest == LocalRest::NextPage {
                    LaterVersions::Of(&shared)
                } else {
                    LaterVersions::OfNone
                },
                last_n: progress.last_n.as_mut(),
                versions: &mut progress.versions,
            };
            let mut documents = match reduced_page(&self.sources.temporal, capture, pass, parts, selection, others).await? {
                ReducedPage::Stored(documents) => documents,
                ReducedPage::Ended(failure) => return Ok(Some(failure)),
            };
            if let Some(earlier) = &progress.earlier {
                if let Err(error) = earlier.keep_current(&self.sources.temporal, capture.target, &mut documents).await {
                    return temporal_failure(error, TemporalStep::Query).map(Some);
                }
                observed.remember(&documents);
            }
            if let Some(failure) = self.store_captured(capture, documents, progress).await? {
                return Ok(Some(failure));
            }
            if progress.last_n.is_none() {
                // Everything of the stretch a source answered is stored with the
                // first page, and this broker holds no instance in two versions.
                shared.clear();
            }
            if here.rest != LocalRest::NextPage {
                break here.rest;
            }
        };
        if progress.last_n.is_none() || pass.settled.is_whole() {
            progress.versions.forget(&entity_ids);
        }
        if let Some(earlier) = &mut progress.earlier {
            earlier.extend(observed);
        }
        if rest == LocalRest::LaterPass {
            progress.read_on.push(CapturePage { entity_ids, held_here });
        }
        Ok(None)
    }

    /// The next page of the instances held here `walk` is at, as far as `pass`
    /// settles them, none without a walk: `narrowed` is the query for the
    /// entities of the capture's page, whose filters do not hold `contributed`.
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
        walk: Option<&mut InstanceWalk>,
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
        narrowed.set_interval(walk.interval());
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
        Ok(match progress.settle_here(walk, pass, local, range.as_ref()) {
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
        documents: Vec<TemporalDocument>,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        // clone: the query counts the entities after the page is stored
        progress.captured.extend(documents.iter().filter_map(TemporalDocument::id).cloned());
        let detail = self.persist_temporal_results(capture, documents).await?;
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
    async fn persist_temporal_results(&self, capture: &TemporalCapture<'_>, documents: Vec<TemporalDocument>) -> Result<ExecutionResultDetails, SnapshotError> {
        let stored = documents.len();
        for document in documents {
            if let Err(error) = self.sources.temporal.record_history(capture.target, document).await {
                error!(snapshot_id = %capture.snapshot_id, query_index = capture.index, error = %error, "Failed to materialize temporal Snapshot results");
                return temporal_failure(error, TemporalStep::Store);
            }
        }
        Ok(success_detail(stored))
    }
}
