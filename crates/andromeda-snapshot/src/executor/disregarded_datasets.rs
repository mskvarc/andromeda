//! Reading a Context Source that disregards the `datasetId`s of a query to the end
//! of the window before anything of the query is stored (clauses 4.5.5.3, 5.7.4.4,
//! 5.16.1.4 and 6.3.10).
//!
//! A source that reads the parameter answers the named datasets alone. One that
//! disregards it can answer, on any of its pages, the more current version of an
//! instance in another dataset, and the query then answers none of that instance.
//! A page stored before it would hold the older one, and could not give it up: its
//! instances became the current state of the branch in place of what stood there.
//!
//! So such a source is read whole first, as every source of a split query with a
//! filter is, and held to the same limit, `federation.query.max_instances` (clause
//! 4.12). Under `lastN` it answers no more than that many instances of each
//! Attribute and dataset. Every other source is read on pass after pass.
//!
//! Only a source that cut its first answer short needs telling. Its answer shows
//! that it disregards the parameter where it holds an instance of another dataset.
//! Where it holds none, the source is asked for the latest instances of a dataset
//! nobody has: one that reads the parameter answers none.

use crate::executor::{
    SnapshotExecutor,
    execution_failure::ExecutionFailure,
    left_out_versions::{LeftOutVersions, is_left_out},
    source_instance_walk::SourceInstanceWalk,
    source_pass::{SourcePass, forwarded_outcome, forwarded_request},
    source_shortfall::SourceShortfall,
    status::failure_detail,
    temporal_capture::{TemporalCapture, capture_refused},
};
use andromeda_failure_classification::result_limit_failure::classify_instance_budget_refusal;
use andromeda_federation::{
    dataset_keeping::DatasetKeeping,
    instance_budget::InstanceBudget,
    linked_pages::LinkedPages,
    outcome::ForwardedTemporalEntities,
    request::{SourcePage, SourcePaging},
    result_budget::ResultBudget,
    source_reach::SourceReach,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    snapshot::ExecutionResultDetails,
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
use std::borrow::Cow;

/// What a source makes of the `datasetId`s it is asked with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DatasetReading {
    /// It answers the instances of those datasets.
    Honoured,
    /// It answers the instances of every dataset.
    Disregarded,
}

impl DatasetReading {
    /// What `answers`, given to a query for `datasets`, show of it.
    fn shown_by<'a>(answers: impl IntoIterator<Item = &'a ForwardedTemporalEntities>, datasets: &DatasetFilter) -> DatasetReading {
        let documents = answers.into_iter().flat_map(|answer| &answer.entities).filter_map(TemporalHistory::instances);
        let shows_another = documents
            .flat_map(TemporalDocument::instances)
            .any(|(name, instance)| is_left_out(name, instance, datasets));
        if shows_another {
            DatasetReading::Disregarded
        } else {
            DatasetReading::Honoured
        }
    }
}

impl SnapshotExecutor {
    /// Read the sources that cut their answer in `pass` short and disregard the
    /// `datasetId`s of the query to the end of the window. `pass` holds the whole of
    /// their answers then, and `sources` asks them no further. The failed sources
    /// met are recorded in `shortfall`.
    ///
    /// Returns the versions the sources hold in other datasets.
    ///
    /// # Errors
    ///
    /// Returns the query's failure: those of a source pass, more instances than one
    /// query gathers, or a partial answer that cannot be read on.
    pub(super) async fn read_out_disregarding(
        &self,
        capture: &TemporalCapture<'_>,
        pass: &mut SourcePass,
        sources: &mut SourceInstanceWalk,
        shortfall: &mut SourceShortfall,
    ) -> Result<LeftOutVersions, ExecutionResultDetails> {
        let datasets = DatasetFilter::from_selectors(capture.params.dataset_id.as_deref().unwrap_or_default());
        if datasets == DatasetFilter::Unfiltered {
            return Ok(LeftOutVersions::default());
        }
        let mut disregarding = Vec::new();
        for registration in pass.cut_short(sources.direction()) {
            let reading = match DatasetReading::shown_by(pass.answers_of(&registration), &datasets) {
                DatasetReading::Disregarded => DatasetReading::Disregarded,
                DatasetReading::Honoured => self.asked_dataset_reading(capture, &registration, shortfall).await?,
            };
            if reading == DatasetReading::Disregarded {
                disregarding.push(registration);
            }
        }
        if !disregarding.is_empty() {
            self.read_out(capture, &disregarding, pass, sources, shortfall).await?;
        }
        Ok(LeftOutVersions::of(pass.answers(), &datasets, capture.window()))
    }

    /// What the source of `registration` makes of `datasetId`, asked for the latest
    /// instances the query selects of the dataset the Snapshot's own identifier
    /// names, which nobody has. A source that fails is recorded in `shortfall` and
    /// taken to read the parameter.
    ///
    /// # Errors
    ///
    /// The failures of [`forwarded_outcome`].
    async fn asked_dataset_reading(
        &self,
        capture: &TemporalCapture<'_>,
        registration: &Identifier,
        shortfall: &mut SourceShortfall,
    ) -> Result<DatasetReading, ExecutionResultDetails> {
        let params = capture.params.latest_in_dataset(capture.snapshot_id.clone()); // clone: the request owns the dataset it names
        let datasets = DatasetFilter::from_selectors(params.dataset_id.as_deref().unwrap_or_default());
        let asked = DatasetKeeping::of(&params, capture.split).asked(Cow::Borrowed(&params));
        let budget = ResultBudget::new(self.sources.forwarding.result_limits());
        let paging = SourcePaging::Page {
            page: SourcePage {
                limit: self.capture_page_size,
                offset: 0,
            },
            linked: &LinkedPages::default(),
            budget: &budget,
        };
        let request = forwarded_request(capture, (&asked, capture.split), paging, SourceReach::Only(registration));
        let forwarded = self.sources.forwarding.forward_temporal_query(&self.sources.live_target, request).await;
        let answers = forwarded_outcome(capture, forwarded)?.results;
        shortfall.record(answers.iter().flat_map(|answer| &answer.warnings));
        Ok(DatasetReading::shown_by(&answers, &datasets))
    }

    /// Read the sources of `registrations`, whose first answers `pass` holds, on to
    /// the end of the window, and give `pass` all they answered.
    ///
    /// # Errors
    ///
    /// The failures of [`SnapshotExecutor::read_out_disregarding`].
    async fn read_out(
        &self,
        capture: &TemporalCapture<'_>,
        registrations: &[Identifier],
        pass: &mut SourcePass,
        sources: &mut SourceInstanceWalk,
        shortfall: &mut SourceShortfall,
    ) -> Result<(), ExecutionResultDetails> {
        let gathered = InstanceBudget::new(self.sources.forwarding.max_query_instances());
        let charge = |answers: &[ForwardedTemporalEntities]| {
            let held = answers.iter().flat_map(|answer| &answer.entities).map(TemporalHistory::instance_count).sum();
            gathered
                .charge(held)
                .map_err(|exceeded| failure_detail(classify_instance_budget_refusal(&exceeded).into_problem()))
        };
        let mut walk = SourceInstanceWalk::new(capture.interval, capture.timeproperty(), capture.params.last_n);
        let mut answers = pass.take_answers_of(registrations);
        charge(&answers)?;
        walk.trim(&mut answers);
        // clone: each request reads the query as asked over the rest of the window
        let mut resumed = capture.params.clone();
        while let Some(interval) = walk
            .next_pass()
            .map_err(|refusal| capture_refused(capture, &ExecutionFailure::SourceWalkRefused(refusal)))?
        {
            resumed.set_interval(interval);
            // clone: the reach names the registrations still asked
            let asked: Vec<Identifier> = registrations
                .iter()
                .filter(|registration| !walk.stopped().contains(registration))
                .cloned()
                .collect();
            let promised = LinkedPages::after_a_cut(walk.cut_short().cloned()); // clone: the pass owns the names of the sources it holds to their word
            let mut next = self.gather_source_pass(capture, &resumed, SourceReach::Among(&asked), promised).await?;
            // An instance an earlier pass answered is charged with that one.
            next.settle(&mut walk);
            charge(next.fresh_answers())?;
            shortfall.record(next.warnings());
            answers.extend(next.into_answers());
        }
        pass.hold_read_out(answers);
        sources.take_over(registrations, walk);
        Ok(())
    }
}
