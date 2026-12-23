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
//! follow, no more than `lastN` of each Attribute of an entity. Without `lastN` the first page
//! of what is held here stores everything the sources answered of the entities,
//! and only its versions are remembered, for the other pages of the same pass:
//! those of every page would be the whole history.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        capture_progress::CaptureProgress,
        captured_pass::CapturePass,
        execution_failure::ExecutionFailure,
        instance_walk::{InstanceWalk, WalkProgress},
        merged_page::{OtherPages, PageParts, PageSelection, ReducedPage, reduced_page},
        status::{failure_detail, success_detail},
        stored_versions::LaterVersions,
        temporal_capture::{TemporalCapture, capture_refused},
        temporal_failure::{TemporalStep, temporal_failure},
    },
};
use andromeda_federation::temporal_result::listed_without_data;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    snapshot::{ExecutionResultDetails, ExecutionResultStatus},
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    page_window::{PageStart, PageWindow},
    projection::expanded_projection::ExpandedProjection,
    temporal::{contributed_entities::ContributedEntities, window::TimeInterval},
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

/// One page of a capture: its entities, and how the parts held here of them are
/// read.
pub(super) struct CapturePage {
    /// The entities, whose parts held here one read reads alike.
    pub(super) entity_ids: Vec<Identifier>,
    /// The read of what this broker holds of them, `None` where it holds
    /// nothing the page is to store.
    pub(super) held_here: Option<HeldHereRead>,
}

/// How the parts held here of a page's entities are read.
#[derive(Debug, Clone, Copy)]
pub(super) struct HeldHereRead {
    /// The window they are read over.
    pub(super) window: TimeInterval,
    /// Which read of them the page makes.
    pub(super) turn: ReadingTurn,
}

/// Which read of the parts held here of its entities a page makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadingTurn {
    /// The first.
    First,
    /// One an earlier pass's read left the older instances to.
    Resumed,
}

impl SnapshotExecutor {
    /// Capture `page` of `pass`: what the sources answered of its entities, as
    /// `progress` holds it, merged with the instances held here, page after page
    /// until everything the pass settles is stored.
    ///
    /// Returns the query's failure, or `None` once the page is stored.
    pub(super) async fn capture_temporal_page(
        &self,
        capture: &TemporalCapture<'_>,
        pass: CapturePass<'_>,
        page: CapturePage,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let CapturePage { entity_ids, held_here } = page;
        let contributed = pass.verdict.contributed_among(&entity_ids);
        let held_to = pass.params.last_n.filter(|_| contributed.is_empty());
        // clone: the page's instances are read by a narrowed copy of the query while its identifier pages read the query as asked
        let mut narrowed = pass.params.clone();
        narrowed.select_only(entity_ids.clone()); // clone: the parts the sources answered are taken by the same identifiers
        let window = held_here.as_ref().map_or(pass.interval, |read| read.window);
        let mut walk = InstanceWalk::new(window, pass.params.timeproperty_or_default(), held_to);
        if held_here.as_ref().is_some_and(|read| read.turn == ReadingTurn::Resumed) {
            walk = walk.holding(entity_ids.iter().cloned()); // clone: the walk remembers the entities beside the page
        }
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
        loop {
            narrowed.set_interval(walk.interval());
            let (mut local, range, projection) = match &held_here {
                Some(_) => match self.local_instances(&narrowed, &contributed, capture).await {
                    Ok(page) => page,
                    Err(LocalReadFailure::Unreadable(id)) => {
                        return Ok(Some(failure_detail(ExecutionFailure::UnreadableEntity { id: &id }.problem())));
                    }
                    Err(LocalReadFailure::Read(error)) => {
                        warn!(snapshot_id = %capture.snapshot_id, query_index = capture.index, error = %error, "Snapshot temporal query failed");
                        return temporal_failure(error, TemporalStep::Query).map(Some);
                    }
                },
                None => match self.sources.temporal.request_projection(pass.params, capture.context).await {
                    Ok(projection) => (Vec::new(), None, projection),
                    Err(error) => return temporal_failure(error, TemporalStep::Query).map(Some),
                },
            };
            // The walk holds the broker's own instances alone to `lastN`: the
            // source walk held what each source answered to it, unless the
            // filters of a split query are applied to it first.
            walk.trim(&mut local);
            let walked = match walk.advance(range.as_ref()) {
                Ok(walked) => walked,
                Err(refusal) => return Ok(Some(capture_refused(capture, &ExecutionFailure::LocalWalkRefused(refusal)))),
            };
            let settled = match (&progress.last_n, walked) {
                (Some(_), WalkProgress::Resumed) => pass.settled.no_older_than(walk.edge()),
                (Some(_), WalkProgress::Complete) | (None, WalkProgress::Resumed | WalkProgress::Complete) => pass.settled,
            };
            if progress.last_n.is_some() {
                settled.keep_in(pass.interval, &mut local);
            }
            // clone: the local histories move into the merge `attrs` is applied after
            selected.extend(local.iter().filter_map(TemporalHistory::id).cloned());
            let parts = PageParts {
                held_here: local,
                answered: progress.parts.take(&entity_ids, settled),
            };
            let selection = PageSelection {
                selected: &selected,
                projection: &projection,
            };
            let others = OtherPages {
                last_n: progress.last_n.as_mut(),
                versions: &mut progress.versions,
                later: match walked {
                    WalkProgress::Resumed | WalkProgress::Complete if !pass.settled.is_whole() => LaterVersions::OfEvery,
                    WalkProgress::Resumed => LaterVersions::Of(&shared),
                    WalkProgress::Complete => LaterVersions::OfNone,
                },
            };
            let documents = match reduced_page(&self.sources.temporal, capture, pass, parts, selection, others).await? {
                ReducedPage::Stored(documents) => documents,
                ReducedPage::Ended(failure) => return Ok(Some(failure)),
            };
            // clone: the query counts the entities after the page is stored
            progress.captured.extend(documents.iter().filter_map(TemporalDocument::id).cloned());
            let detail = self.persist_temporal_results(capture, documents).await?;
            if detail.result_status == ExecutionResultStatus::Failure {
                return Ok(Some(detail));
            }
            if progress.last_n.is_none() {
                // Everything a source answered is stored with the first page, and
                // this broker holds no instance in two versions.
                shared.clear();
            }
            match walked {
                WalkProgress::Complete => break,
                WalkProgress::Resumed if progress.last_n.is_some() && settled == pass.settled => break,
                WalkProgress::Resumed => {}
            }
        }
        if pass.settled.is_whole() {
            progress.versions.forget(&entity_ids);
        }
        Ok(None)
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
