//! Storing what one pass of a snapshot temporal capture settles (clauses
//! 5.7.4.4 and 5.16.1.4).
//!
//! A pass takes the entities held here page by page, each page with what the
//! sources answered of its entities, and then those the sources alone hold, so
//! every part the pass has of an entity is merged before any of it is stored.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        capture_progress::CaptureProgress,
        settled_stretch::SettledStretch,
        split_verdict::SplitVerdict,
        temporal_capture::TemporalCapture,
        temporal_failure::{TemporalStep, temporal_failure},
        temporal_local_entities::LocalEntities,
        temporal_page_capture::{CapturePage, HeldHereRead, ReadingTurn},
    },
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::snapshot::ExecutionResultDetails;
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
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
}

/// The entities of a pass whose parts held here are read alike.
pub(super) struct HeldHere<'p> {
    /// The entities, page by page.
    pub(super) entities: LocalEntities,
    /// What was decided of the split filters over them.
    pub(super) verdict: &'p SplitVerdict,
    /// The window their parts are read over.
    pub(super) window: TimeInterval,
    /// Which read of them the pass makes.
    pub(super) turn: ReadingTurn,
}

impl SnapshotExecutor {
    /// Capture the stretch `pass` settles of the entities an earlier pass left
    /// the older instances of to it.
    ///
    /// A values filter, a geoquery or a Scope query selects an entity by the
    /// whole window, so the parts held here of a query with one are read over it
    /// again, as the first pass read them.
    ///
    /// Returns the query's failure, or `None` once they are stored.
    pub(super) async fn capture_read_on(
        &self,
        capture: &TemporalCapture<'_>,
        pass: CapturePass<'_>,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        if progress.read_on.entity_ids.is_empty() {
            return Ok(None);
        }
        let verdict = progress.read_on.verdict();
        let held_here = HeldHere {
            entities: LocalEntities::Admitted(progress.read_on.entity_ids.clone().into_iter()), // clone: the later passes read the same entities on
            verdict: &verdict,
            window: if capture.params.filters_merged_entities() {
                capture.interval
            } else {
                pass.settled.of(pass.interval)
            },
            turn: ReadingTurn::Resumed,
        };
        self.capture_held_here(capture, pass, held_here, progress).await
    }

    /// Capture `held_here`, page by page, each page with what the sources
    /// answered of its entities.
    ///
    /// Returns the query's failure, or `None` once every page is stored.
    pub(super) async fn capture_held_here(
        &self,
        capture: &TemporalCapture<'_>,
        pass: CapturePass<'_>,
        held_here: HeldHere<'_>,
        progress: &mut CaptureProgress,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        let HeldHere {
            mut entities,
            verdict,
            window,
            turn,
        } = held_here;
        loop {
            let page = match self.next_local_page(capture, &mut entities, verdict.contributed()).await {
                Ok(page) => page,
                Err(error) => {
                    warn!(snapshot_id = %capture.snapshot_id, query_index = capture.index, error = %error, "Snapshot temporal query failed");
                    return temporal_failure(error, TemporalStep::Query).map(Some);
                }
            };
            let continues = entities.continues_after(&page, self.capture_page_size);
            let entity_ids: Vec<Identifier> = page.into_iter().filter(|entity_id| verdict.keeps(entity_id)).collect();
            let contributed = verdict.contributed_among(&entity_ids);
            let page = CapturePage {
                entity_ids,
                held_here: Some(HeldHereRead { window, turn, contributed }),
            };
            if let Some(failure) = self.capture_temporal_page(capture, pass, page, progress).await? {
                return Ok(Some(failure));
            }
            if !continues {
                return Ok(None);
            }
        }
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
        let whole = CapturePass {
            params: capture.params,
            interval: capture.interval,
            settled: SettledStretch::new(None, capture.params.timeproperty_or_default()),
        };
        self.capture_held_elsewhere(capture, whole, progress).await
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
