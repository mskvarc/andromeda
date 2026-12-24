//! What a captured query's `attrs` list selects the entities of a split
//! collection by, where the sources keep the datasets it names (clause 5.7.4.4).
//!
//! The list selects an entity by an instance of any dataset, and step S8 keeps
//! the named datasets afterwards. A source told the datasets alone says nothing
//! of the others, so it is asked once more, as Query Temporal Evolution of
//! Entities asks it, for the latest instance of each listed attribute. The list
//! selects over the window the query asked for, which the passes over the rest
//! of it read on, so it is asked for once.

use crate::executor::{
    SnapshotExecutor,
    execution_failure::ExecutionFailure,
    source_instance_walk::SourceInstanceWalk,
    source_parts::SourceParts,
    source_pass::SourcePass,
    source_shortfall::SourceShortfall,
    temporal_capture::{TemporalCapture, capture_refused},
};
use andromeda_federation::{dataset_keeping::DatasetKeeping, source_reach::SourceReach, split_entities::SplitEntities};
use andromeda_ngsi_ld_model::snapshot::ExecutionResultDetails;

impl SnapshotExecutor {
    /// The latest instance of each attribute the `attrs` of the query lists that
    /// the sources hold in its window, whatever the dataset; none where the
    /// answers to the query itself show what the list selects by. A source that
    /// failed `answered`, its answer to the query, is not asked.
    ///
    /// # Errors
    ///
    /// Returns the query's failure: those of
    /// [`SnapshotExecutor::every_source_page`], or a partial answer that cannot
    /// be read on.
    pub(super) async fn selecting_answers(
        &self,
        capture: &TemporalCapture<'_>,
        answered: &SourcePass,
        shortfall: &mut SourceShortfall,
    ) -> Result<SourceParts, ExecutionResultDetails> {
        let mut selecting = SourceParts::default();
        match DatasetKeeping::of(capture.params, capture.split) {
            DatasetKeeping::SourcesBesideSelection => {}
            DatasetKeeping::Sources | DatasetKeeping::Merge => return Ok(selecting),
        }
        let mut latest = capture.params.latest_listed_in_window();
        let mut walk = SourceInstanceWalk::new(capture.interval, latest.timeproperty_or_default(), latest.last_n);
        walk.stop_asking(answered.unanswering().cloned().collect()); // clone: the walk remembers whom it asks no further
        loop {
            let mut pass = self
                .every_source_page(capture, &latest, SplitEntities::Complete, SourceReach::Excluding(walk.stopped()))
                .await?;
            shortfall.record(pass.warnings());
            pass.settle(&mut walk);
            selecting.gather(pass.into_answers());
            match walk.next_pass() {
                Ok(Some(interval)) => latest.set_interval(interval),
                Ok(None) => return Ok(selecting),
                Err(refusal) => return Err(capture_refused(capture, &ExecutionFailure::SourceWalkRefused(refusal))),
            }
        }
    }
}
