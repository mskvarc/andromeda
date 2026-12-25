//! Reading each context source's temporal history to the end of the queried
//! window (clauses 5.7.4.4 and 6.3.10).
//!
//! A source answers a temporal query in pages along two dimensions. The
//! entities it holds are paged by its `next` pointers, which the source walk
//! follows; the instances of each entity are cut at the clause 6.3.10 page
//! size, which the source says with a 206 and a `Content-Range` naming the
//! instants it did answer for. An aggregate of the merged instances (clause
//! 5.7.4.4) needs every instance of the window, so the walk asks the source
//! again with the window resumed at the instant the answer stopped at, until
//! no answer is partial or the source leads no further ([`SourceProgress`]).
//!
//! A filter selects an entity over the window of the query, and is not asked again
//! with a part of it: a source that stops short of the end of a filtered answer is
//! asked which entities it selects, and for their history without the filter from
//! the start of the window on ([`FilteredQuery`]).
//!
//! An entity the source left out of its first answer comes with the Scopes in
//! force in the rest of the window, so the answer says which those are.
//!
//! A Scope history is asked for beside the latest instance of each Attribute, and
//! an answer that stops short of those has all that was asked for, so none is
//! resumed. Its events are charged as the instances are.

use crate::{
    FederationService,
    alike_reads::AskedRead,
    fresh_instances::fresh_instances,
    incomplete_answer::history_cut_short,
    partial_page::{PartialPage, nearest_range_end},
    query_forwarding_error::QueryForwardingError,
    read_fan_out::{ForwardedGetConditions, ForwardedRead, SourceAnswer},
    received_temporal_answer::{InstanceFiltering, ReceivedTemporalAnswer},
    result_budget::ResultBudget,
    selected_history::FilteredQuery,
    source_paging::{HistoryBudget, TemporalAnswer},
    source_progress::{ResumedPass, SourceProgress, WindowReading},
    temporal_answer_reading::ReadTemporalEntity,
};
use andromeda_fan_out::bounded::fan_out_unordered;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::{
    identifier::Identifier,
    time::{date_time::NgsiLdDateTime, rendering::instant_text},
    time_prop::TimeProp,
    time_rel::TimeRel,
};
use andromeda_ngsi_ld_model::{received::ContextualEntity, registration::ContextSourceRegistration, temporal::temporal_body::EvolutionShape};
use andromeda_ngsi_ld_query::temporal::{instance_page::PageDirection, window::TimeInterval};
use chrono::{DateTime, Utc};
use futures::{StreamExt, future::join_all, stream};
use indexmap::IndexSet;
use std::collections::HashSet;
use url::Url;

/// The window parameters a resumed request rewrites.
const WINDOW_PARAMETERS: [&str; 3] = ["timerel", "timeAt", "endTimeAt"];

impl FederationService {
    /// Walk every target's answer to its last page and, where `asked` is for the
    /// instances of the window, its history to the end of it, all targets
    /// concurrently.
    ///
    /// # Errors
    ///
    /// Returns [`QueryForwardingError::TooManyResults`] once the targets
    /// together answer with more entities than the entity budget allows, and
    /// [`QueryForwardingError::TooManyInstances`] once they answer with more
    /// instances than the instance budget allows (clause 4.12).
    pub(crate) async fn fan_out_history_walk(
        &self,
        targets: Vec<(ContextSourceRegistration, ForwardedRead)>,
        conditions: ForwardedGetConditions<'_>,
        budget: HistoryBudget<'_>,
        asked: TemporalAnswer,
    ) -> Result<Vec<SourceAnswer<ReceivedTemporalAnswer<ReadTemporalEntity>>>, QueryForwardingError> {
        let alike = self.alike_reads(targets, conditions).await;
        fan_out_unordered(alike, self.csr_concurrency.get(), |reads| {
            join_all(reads.into_iter().map(|one| async move {
                let AskedRead { registration, read, answers } = one;
                self.walk_history(&registration, read, conditions.reading(answers.as_ref()), budget, asked)
                    .await
            }))
        })
        .flat_map(stream::iter)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect()
    }

    /// Walk one target's answer, then resume one `asked` for the instances of the
    /// window past every partial answer until it is exhausted. Each walk is read under the contexts its
    /// evolutions were written in before its instances are counted.
    async fn walk_history(
        &self,
        registration: &ContextSourceRegistration,
        first: ForwardedRead,
        conditions: ForwardedGetConditions<'_>,
        budget: HistoryBudget<'_>,
        asked: TemporalAnswer,
    ) -> Result<SourceAnswer<ReceivedTemporalAnswer<ReadTemporalEntity>>, QueryForwardingError> {
        let first_url = match &first {
            ForwardedRead::Get(Ok(url)) => Some(url.clone()), // clone: every resumed request rewrites the first request's window
            ForwardedRead::Get(Err(_)) | ForwardedRead::PostQuery { .. } => None,
        };
        let walked = self
            .walk_source::<ReceivedTemporalAnswer<ContextualEntity>>(registration, first, conditions, budget.entities)
            .await?;
        let mut answer = self.read_source_answer(walked, EvolutionShape::Instances).await;
        let Some(gathered) = answer.entry.as_mut() else {
            return Ok(answer);
        };
        let stops_short = nearest_range_end(&gathered.partial_pages, PageDirection::Forward).is_some();
        let filtered = match asked {
            TemporalAnswer::Instances if stops_short => first_url.as_ref().and_then(FilteredQuery::of),
            TemporalAnswer::Instances | TemporalAnswer::AsRequested | TemporalAnswer::Scope => None,
        };
        if let Some(filtered) = filtered {
            self.read_selected(registration, &filtered, gathered, conditions, budget).await?;
            return Ok(answer);
        }
        budget.instances.charge(gathered.instance_count())?;
        match asked {
            TemporalAnswer::Instances => {
                self.read_on(registration, first_url.as_ref(), gathered, conditions, budget).await?;
            }
            TemporalAnswer::AsRequested | TemporalAnswer::Scope => {}
        }
        Ok(answer)
    }

    /// Put in the place of `gathered`, which the source stopped short of the end of,
    /// the history of every entity `filtered` selects over the window, read to its
    /// end without the filter. Where the source fails one of the requests or stops
    /// short of naming every entity, or the filter follows a Relationship, `gathered`
    /// stays, complete up to where it stopped.
    ///
    /// # Errors
    ///
    /// As [`FederationService::fan_out_history_walk`].
    async fn read_selected(
        &self,
        registration: &ContextSourceRegistration,
        filtered: &FilteredQuery<'_>,
        gathered: &mut ReceivedTemporalAnswer<ReadTemporalEntity>,
        conditions: ForwardedGetConditions<'_>,
        budget: HistoryBudget<'_>,
    ) -> Result<(), QueryForwardingError> {
        if filtered.follows_a_relationship() {
            return cut_short(registration, gathered, Vec::new(), budget);
        }
        let mut selected: IndexSet<Identifier> = gathered.entities.iter().filter_map(|read| read.id.clone()).collect(); // clone: the entities are named in requests of their own
        match self.read_whole(registration, filtered.selection(), conditions, budget).await? {
            // An entity the selection does not name may lie past the stop of `gathered`.
            Ok(Some(selection)) if !selection.partial_pages.is_empty() => return cut_short(registration, gathered, selection.warnings, budget),
            Ok(selection) => selected.extend(selection.into_iter().flat_map(|answer| answer.entities).filter_map(|read| read.id)),
            Err(failed) => return cut_short(registration, gathered, failed, budget),
        }
        let mut whole: Vec<ReceivedTemporalAnswer<ReadTemporalEntity>> = Vec::new();
        let mut charged = 0;
        for history in filtered.histories(&selected.into_iter().collect::<Vec<_>>()) {
            match self.read_whole(registration, history.clone(), conditions, budget).await? {
                // clone: every resumed request rewrites the window of the first
                Ok(Some(mut read)) => {
                    charged += read.instance_count();
                    budget.instances.charge(read.instance_count())?;
                    charged += self.read_on(registration, Some(&history), &mut read, conditions, budget).await?;
                    whole.push(read);
                }
                Ok(None) => {}
                Err(failed) => {
                    budget.instances.release(charged);
                    return cut_short(registration, gathered, failed, budget);
                }
            }
        }
        gathered.entities.clear();
        gathered.partial_pages.clear();
        gathered.filtering = InstanceFiltering::LeftToTheReader;
        for read in whole {
            gathered.entities.extend(read.entities);
            gathered.warnings.extend(read.warnings);
            gathered.dropped.absorb(read.dropped);
            gathered.partial_pages.extend(read.partial_pages);
            gathered.late.extend(read.late);
        }
        Ok(())
    }

    /// Every page of entities the source answers `request` with, or the warnings of
    /// its failure. `None` where the walk read no answer.
    ///
    /// The entities are ones the first walk counted, so the request is bounded on its
    /// own rather than charged to the entity budget a second time.
    async fn read_whole(
        &self,
        registration: &ContextSourceRegistration,
        request: Url,
        conditions: ForwardedGetConditions<'_>,
        budget: HistoryBudget<'_>,
    ) -> Result<Result<Option<ReceivedTemporalAnswer<ReadTemporalEntity>>, Vec<NgsiLdWarning>>, QueryForwardingError> {
        let entities = ResultBudget::new(budget.entities.limits());
        let walked = self
            .walk_source::<ReceivedTemporalAnswer<ContextualEntity>>(registration, ForwardedRead::Get(Ok(request)), conditions, &entities)
            .await?;
        if walked.standing.is_failure() || walked.standing.is_refusal() {
            return Ok(Err(walked.entry.map_or_default(|answer| answer.warnings)));
        }
        Ok(Ok(match walked.entry {
            Some(answer) => Some(self.read_temporal_answer(answer, EvolutionShape::Instances).await),
            None => None,
        }))
    }

    /// Resume `gathered`, what the source answered `first_url` with, past every
    /// partial answer until the window is exhausted. Returns how many instances it
    /// charged.
    async fn read_on(
        &self,
        registration: &ContextSourceRegistration,
        first_url: Option<&Url>,
        gathered: &mut ReceivedTemporalAnswer<ReadTemporalEntity>,
        conditions: ForwardedGetConditions<'_>,
        budget: HistoryBudget<'_>,
    ) -> Result<usize, QueryForwardingError> {
        let answered_first = gathered.entities.len();
        let mut charged = 0;
        let mut progress = SourceProgress::default();
        let mut resumed: Option<ResumedPass> = None;
        let mut window = WindowReading::Honoured;
        while let Some(stopped_at) = nearest_range_end(&gathered.partial_pages, PageDirection::Forward) {
            // The stop stays on the answer: a history that leads no further, or can't be
            // resumed, is complete only up to it (clause 6.3.10).
            if let Some(ended) = progress.end_of(&registration.id, resumed, Some(stopped_at), window) {
                gathered.warnings.push(ended);
                break;
            }
            let rest = first_url.and_then(|url| resumed_window(url, stopped_at).zip(timeproperty_of(url)));
            let Some((rest, timeproperty)) = rest else {
                gathered.warnings.push(history_cut_short(&registration.id));
                break;
            };
            // A page that named no range cannot be resumed, so the answer stays
            // incomplete past it whatever the resumed walk answers.
            gathered.partial_pages.retain(PartialPage::is_unranged);
            // The resumed walk gathers entities the first one already counted,
            // so it is bounded on its own rather than charged to the request's
            // budget a second time.
            let resumed_budget = ResultBudget::new(budget.entities.limits());
            let page = self
                .walk_source::<ReceivedTemporalAnswer<ContextualEntity>>(registration, ForwardedRead::Get(Ok(rest)), conditions, &resumed_budget)
                .await?;
            let Some(page) = page.entry else {
                break;
            };
            let page = self.read_temporal_answer(page, EvolutionShape::Instances).await;
            // The pages of one entity are put together once they are read into
            // the model, each instance once, and so each is charged.
            let fresh = fresh_instances(&page.entities, &gathered.entities, timeproperty);
            budget.instances.charge(fresh)?;
            charged += fresh;
            let pass = ResumedPass {
                at: stopped_at,
                direction: PageDirection::Forward,
            };
            window = pass.window_reading(page.axis_instants(timeproperty));
            progress.bring(page.axis_instants(timeproperty).filter(|instant| pass.reads_on_to(*instant)).count());
            resumed = Some(pass);
            gathered.entities.extend(page.entities);
            gathered.warnings.extend(page.warnings);
            gathered.dropped.absorb(page.dropped);
            gathered.partial_pages.extend(page.partial_pages);
        }
        gathered.late = late_among(&gathered.entities, answered_first);
        Ok(charged)
    }
}

/// Leave `gathered` as the source of `registration` answered it, `failed` being the
/// warnings of the request for the rest: it is complete up to where it stopped
/// (clause 6.3.10).
fn cut_short(
    registration: &ContextSourceRegistration,
    gathered: &mut ReceivedTemporalAnswer<ReadTemporalEntity>,
    failed: Vec<NgsiLdWarning>,
    budget: HistoryBudget<'_>,
) -> Result<(), QueryForwardingError> {
    budget.instances.charge(gathered.instance_count())?;
    gathered.warnings.extend(failed);
    gathered.warnings.push(history_cut_short(&registration.id));
    Ok(())
}

/// The entities of `gathered` the first `answered_first` elements of it don't name.
fn late_among(gathered: &[ReadTemporalEntity], answered_first: usize) -> Vec<Identifier> {
    let Some((first, rest)) = gathered.split_at_checked(answered_first).filter(|(_, rest)| !rest.is_empty()) else {
        return Vec::new();
    };
    let named: HashSet<&Identifier> = first.iter().filter_map(|read| read.id.as_ref()).collect();
    let late: IndexSet<&Identifier> = rest.iter().filter_map(|read| read.id.as_ref()).filter(|id| !named.contains(id)).collect();
    late.into_iter().cloned().collect() // clone: the entities are named in a request of their own
}

/// The Temporal Property the window of `first` is on, or `None` when it does not read.
fn timeproperty_of(first: &Url) -> Option<TimeProp> {
    match first.query_pairs().find(|(name, _)| name == "timeproperty") {
        Some((_, value)) => value.parse().ok(),
        None => Some(TimeProp::default()),
    }
}

/// `first` with its window resumed at `stopped_at` (clause 6.3.10), or `None`
/// when its window does not read. A retrieval may name no window (Table
/// 6.19.3.1-1), and what remains of the whole history is the `after` window
/// from there.
fn resumed_window(first: &Url, stopped_at: DateTime<Utc>) -> Option<Url> {
    let pairs: Vec<(String, String)> = first.query_pairs().map(|(name, value)| (name.into_owned(), value.into_owned())).collect();
    let value_of = |name: &str| pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
    let instant_of = |name: &str| value_of(name).map(|raw| raw.parse::<NgsiLdDateTime>().map(NgsiLdDateTime::get)).transpose();
    let timerel = value_of("timerel").map(str::parse::<TimeRel>).transpose().ok()?;
    let interval = TimeInterval::from_parts(timerel, instant_of("timeAt").ok()?, instant_of("endTimeAt").ok()?).ok()?;
    let (timerel, time_at, end_time_at) = interval.resumed_at(stopped_at).parts();
    let resumed = [
        ("timerel", timerel.map(|relation| relation.to_string())),
        ("timeAt", time_at.map(instant_text)),
        ("endTimeAt", end_time_at.map(instant_text)),
    ];
    let mut url = first.clone(); // clone: the resumed request is the first one with another window
    {
        let mut query = url.query_pairs_mut();
        query.clear();
        for (name, value) in pairs.iter().filter(|(name, _)| !WINDOW_PARAMETERS.contains(&name.as_str())) {
            query.append_pair(name, value);
        }
        for (name, value) in resumed.iter().filter_map(|(name, value)| value.as_deref().map(|value| (name, value))) {
            query.append_pair(name, value);
        }
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    use crate::temporal_history_walk::resumed_window;
    use andromeda_ngsi_ld_lexicon::time::date_time::NgsiLdDateTime;
    use chrono::{DateTime, Utc};
    use url::Url;

    fn at(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()
    }

    /// Clause 6.3.10: what remains of a `before` window after the instant the
    /// answer stopped at is the `between` window from there to its end.
    #[test]
    fn a_before_window_resumes_as_between() {
        let first =
            Url::parse("http://source/ngsi-ld/v1/temporal/entities?type=Vehicle&timerel=before&timeAt=2030-01-01T00:00:00Z&limit=1000").expect("a valid URL");
        let resumed = resumed_window(&first, at("2020-01-02T00:00:00Z")).expect("a window to resume");
        pretty_assertions::assert_eq!(
            resumed.query(),
            Some("type=Vehicle&limit=1000&timerel=between&timeAt=2020-01-02T00%3A00%3A00Z&endTimeAt=2030-01-01T00%3A00%3A00Z")
        );
    }

    /// An `after` window resumes as an `after` window opening where the answer
    /// stopped.
    #[test]
    fn an_after_window_resumes_where_the_answer_stopped() {
        let first = Url::parse("http://source/t?timerel=after&timeAt=2019-01-01T00:00:00Z").expect("a valid URL");
        let resumed = resumed_window(&first, at("2020-01-02T00:00:00Z")).expect("a window to resume");
        pretty_assertions::assert_eq!(resumed.query(), Some("timerel=after&timeAt=2020-01-02T00%3A00%3A00Z"));
    }

    /// Table 6.19.3.1-1 leaves the window of a retrieval optional: the rest of
    /// the whole history opens where the answer stopped.
    #[test]
    fn a_retrieval_without_a_window_resumes_as_an_after_window() {
        let first = Url::parse("http://source/t/urn:ngsi-ld:Vehicle:1?attrs=speed").expect("a valid URL");
        let resumed = resumed_window(&first, at("2020-01-02T00:00:00Z")).expect("a window to resume");
        pretty_assertions::assert_eq!(resumed.query(), Some("attrs=speed&timerel=after&timeAt=2020-01-02T00%3A00%3A00Z"));
    }

    #[test]
    fn a_window_that_does_not_read_is_not_resumed() {
        let first = Url::parse("http://source/t?timerel=around&timeAt=2020-01-01T00:00:00Z").expect("a valid URL");
        assert!(resumed_window(&first, at("2020-01-02T00:00:00Z")).is_none());
    }
}
