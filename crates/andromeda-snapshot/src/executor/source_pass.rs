//! One pass of a snapshot temporal capture over its Context Sources: every
//! offset page they answer over one window, read whole before any of it is
//! stored (clauses 4.12, 5.16.1.4 and 6.3.10).
//!
//! Query Temporal Evolution of Entities reads every source's answer to its
//! last page before it answers, charging every page to the budget of the
//! request (clause 4.12). A pass is that request: the first over the window the
//! query asked for, and each later one over the window resumed past a partial
//! answer, which a client following the range asks as a request of its own.
//! Every page of a pass is charged to one budget, and the pass is read whole
//! before the capture stores any of it, so a refused pass stores nothing.
//!
//! The pass holds the pages as the sources answered them until it is settled,
//! which leaves out what an earlier page or pass captured. A split query with a
//! filter to decide over the gathered parts is answered in one pass instead,
//! every source's history of the whole window.
//!
//! A forwarding that fails is read as Query Temporal Evolution of Entities
//! reads it: one this broker's own store failed fails the query, and any other
//! leaves the capture with the local answer. A source that fails leaves the
//! pass with what the others answered, and the warning that names it. So does
//! one that repeats a page in the place of the one it named, or whose answers to
//! the rest of the window lead no further, with what it had answered: no later page
//! or pass asks it.

use crate::executor::{
    SnapshotExecutor,
    answered_pages::AnsweredPages,
    execution_failure::ExecutionFailure,
    source_instance_walk::{SourceInstanceWalk, refuse_unpositioned},
    split_verdict::SplitVerdict,
    status::failure_detail,
    temporal_capture::{TemporalCapture, capture_refused},
};
use andromeda_failure_classification::{
    forwarding_failure::local_federation_failure,
    result_limit_failure::{classify_instance_budget_refusal, classify_result_budget_refusal},
};
#[cfg(test)]
use andromeda_federation::result_budget::ResultLimits;
use andromeda_federation::{
    dataset_keeping::DatasetKeeping,
    in_effect_probe::InEffectReading,
    linked_pages::LinkedPages,
    operation::ForwardingOperation,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    query_forwarding_error::QueryForwardingError,
    refused_aggregate::RefusedAggregate,
    request::{CsrModeFilter, EntityMapInUse, ForwardTemporalQueryRequest, TriggeringRequest},
    result_budget::{ResultBudget, ResultBudgetExceeded},
    source_paging::{SourcePage, SourcePaging},
    source_reach::SourceReach,
    split_entities::SplitEntities,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    snapshot::ExecutionResultDetails,
    temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
};
use andromeda_ngsi_ld_query::temporal::instance_page::PageDirection;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use indexmap::IndexSet;
#[cfg(test)]
use std::num::NonZeroU32;
use std::{borrow::Cow, collections::HashSet, mem};
use tracing::warn;

/// Every offset page the sources answered over one window, not yet stored.
pub(super) struct SourcePass {
    /// Every source's answer on every page, in the order they were asked for,
    /// none of them cut short at no readable range: as the sources answered
    /// them until the pass is settled, then each trimmed of what an earlier page
    /// or pass answered.
    answers: Vec<ForwardedTemporalEntities>,
    /// The answers of the sources read to the end of the window apart, each entity
    /// of them trimmed of what an earlier answer of its source held.
    read_out: Vec<ForwardedTemporalEntities>,
    /// The budget every page of the pass was charged to.
    budget: ResultBudget,
    /// The registrations whose source repeated a page in this pass.
    repeating: Vec<Identifier>,
    /// The registrations whose source failed a page of this pass.
    failing: Vec<Identifier>,
}

impl SourcePass {
    /// The one pass of a query whose sources answered `histories`, everything
    /// they hold of its window, charged to `budget`; the sources of the
    /// registrations `failing` failed it.
    pub(super) const fn of_histories(histories: Vec<ForwardedTemporalEntities>, budget: ResultBudget, failing: Vec<Identifier>) -> SourcePass {
        SourcePass {
            answers: histories,
            read_out: Vec::new(),
            budget,
            repeating: Vec::new(),
            failing,
        }
    }

    /// Every source's answers.
    pub(super) fn answers(&self) -> impl Iterator<Item = &ForwardedTemporalEntities> {
        self.answers.iter().chain(&self.read_out)
    }

    /// The answers no walk trimmed yet.
    pub(super) fn fresh_answers(&self) -> &[ForwardedTemporalEntities] {
        &self.answers
    }

    /// The answers of the source of `registration`.
    pub(super) fn answers_of<'p>(&'p self, registration: &'p Identifier) -> impl Iterator<Item = &'p ForwardedTemporalEntities> {
        self.answers().filter(move |answer| answer.registration_id.as_ref() == Some(registration))
    }

    /// The registrations whose source cut its answer short, read in `direction`, and
    /// repeated no page of it.
    pub(super) fn cut_short(&self, direction: PageDirection) -> Vec<Identifier> {
        let cut = self.answers.iter().filter(|answer| answer.nearest_range_end(direction).is_some());
        // clone: the registrations are named in requests of their own
        let cut: IndexSet<Identifier> = cut.filter_map(|answer| answer.registration_id.clone()).collect();
        cut.into_iter().filter(|registration| !self.repeating.contains(registration)).collect()
    }

    /// Take the answers of the sources of `registrations` out of the pass.
    pub(super) fn take_answers_of(&mut self, registrations: &[Identifier]) -> Vec<ForwardedTemporalEntities> {
        let of_these =
            |answer: &mut ForwardedTemporalEntities| answer.registration_id.as_ref().is_some_and(|registration| registrations.contains(registration));
        self.answers.extract_if(.., of_these).collect()
    }

    /// Hold `answers`, what sources read to the end of the window apart answered.
    pub(super) fn hold_read_out(&mut self, answers: Vec<ForwardedTemporalEntities>) {
        self.read_out.extend(answers);
    }

    /// Whether a source answered an entity on any page of the pass.
    pub(super) fn holds_entities(&self) -> bool {
        self.answers().any(|answer| !answer.entities.is_empty())
    }

    /// Whether a source answered part of the window alone, and is to be read on.
    pub(super) fn is_partial(&self) -> bool {
        self.answers.iter().any(|answer| !answer.partial_pages.is_empty())
    }

    /// The distinct entities the pass answers.
    pub(super) fn identifiers(&self) -> HashSet<&Identifier> {
        self.answers()
            .flat_map(|answer| answer.entities.iter().filter_map(|history| history.id()))
            .collect()
    }

    /// The instances of every entity part the pass answers.
    pub(super) fn answered_documents(&self) -> impl Iterator<Item = &TemporalDocument> {
        self.answers().flat_map(|answer| answer.entities.iter()).filter_map(TemporalHistory::instances)
    }

    /// The registrations whose source failed the pass or repeated a page of it.
    pub(super) fn unanswering(&self) -> impl Iterator<Item = &Identifier> {
        self.failing.iter().chain(&self.repeating)
    }

    /// Whether a merged collection of `entities` distinct entities fits the
    /// entity limit the pass was charged under (clause 4.12).
    ///
    /// # Errors
    ///
    /// Returns [`ResultBudgetExceeded::DistinctEntities`] when it does not.
    pub(super) fn admit_collection(&self, entities: usize) -> Result<(), ResultBudgetExceeded> {
        self.budget.admit_collection(u64::try_from(entities).unwrap_or(u64::MAX))
    }

    /// Leave out of every answer what `walk` says an earlier page or pass
    /// answered, but for the sources read to the end apart. The walk asks the
    /// sources that repeated a page no further, nor those that this pass read as far
    /// as they go, whose answers are given the warning that reports it.
    pub(super) fn settle(&mut self, walk: &mut SourceInstanceWalk) {
        walk.stop_asking(mem::take(&mut self.repeating));
        walk.trim(&mut self.answers);
    }

    /// Leave out of every answer the entities `verdict` drops.
    pub(super) fn keep_selected(&mut self, verdict: &SplitVerdict) {
        for answer in &mut self.answers {
            answer.entities.retain(|history| history.id().is_none_or(|entity_id| verdict.keeps(entity_id)));
        }
    }

    /// Every source's answer on every page, in the order they were asked for, those
    /// of the sources read to the end apart last.
    pub(super) fn into_answers(self) -> Vec<ForwardedTemporalEntities> {
        let mut answers = self.answers;
        answers.extend(self.read_out);
        answers
    }

    /// The clause 6.3.17 warnings every source answered with.
    pub(super) fn warnings(&self) -> impl Iterator<Item = &NgsiLdWarning> {
        self.answers.iter().flat_map(|answer| answer.warnings.iter())
    }
}

impl SnapshotExecutor {
    /// Ask the sources of `reach` for `params`, `promised` saying which of them said
    /// that they have it. A source keeps the datasets `params` names itself where
    /// [`DatasetKeeping`] says so.
    ///
    /// # Errors
    ///
    /// The failures of [`SnapshotExecutor::every_source_page`].
    pub(super) async fn gather_source_pass(
        &self,
        capture: &TemporalCapture<'_>,
        params: &TemporalQueryParameters,
        reach: SourceReach<'_>,
        promised: LinkedPages,
    ) -> Result<SourcePass, ExecutionResultDetails> {
        let asked = DatasetKeeping::of(params, capture.split).asked(Cow::Borrowed(params));
        self.every_source_page(capture, &asked, capture.split, reach, promised).await
    }

    /// Ask the sources of `reach` for every page of `params` under `split` and one
    /// budget. After the first page each is asked
    /// for the one it named, or for the next offset where it named none, and those
    /// that hold no more are not asked. The first is one `promised` says which sources
    /// said they have.
    ///
    /// # Errors
    ///
    /// Returns the query's failure: the pass exceeds its budget, the
    /// forwarding failed in this broker's own store, a partial answer names no
    /// instant to read on from, or the pages run past the offsets a source can
    /// be asked for.
    pub(super) async fn every_source_page(
        &self,
        capture: &TemporalCapture<'_>,
        params: &TemporalQueryParameters,
        split: SplitEntities,
        reach: SourceReach<'_>,
        promised: LinkedPages,
    ) -> Result<SourcePass, ExecutionResultDetails> {
        let budget = ResultBudget::new(self.sources.forwarding.result_limits());
        let mut answers = Vec::new();
        let mut failing = Vec::new();
        let mut answered = AnsweredPages::of_size(self.capture_page_size, budget.limits());
        let mut repeating = Vec::new();
        let mut linked = promised;
        let mut asked_on: Option<Vec<Identifier>> = None;
        let mut offset = 0_u32;
        loop {
            let page = SourcePaging::Page {
                page: SourcePage {
                    limit: self.capture_page_size,
                    offset,
                },
                linked: &linked,
                budget: &budget,
            };
            let reach = asked_on.as_deref().map_or(reach, SourceReach::Among);
            let forwarded = self
                .sources
                .forwarding
                .forward_temporal_query(&self.sources.live_target, forwarded_request(capture, (params, split), page, reach))
                .await;
            let ForwardReadOutcome {
                results: mut forwarded,
                sources,
            } = forwarded_outcome(capture, forwarded)?;
            failing.extend(sources.failing);
            refuse_unpositioned(&forwarded).map_err(|refusal| capture_refused(capture, &ExecutionFailure::SourceWalkRefused(refusal)))?;
            let read = answered.read(&mut forwarded, |registration| sources.linked.follow(registration));
            answers.extend(forwarded);
            repeating.extend(read.repeating);
            if read.promising.is_empty() {
                return Ok(SourcePass {
                    answers,
                    read_out: Vec::new(),
                    budget,
                    repeating,
                    failing,
                });
            }
            asked_on = Some(read.promising);
            linked = sources.linked;
            offset = offset
                .checked_add(self.capture_page_size)
                .ok_or_else(|| capture_refused(capture, &ExecutionFailure::OffsetOverflow))?;
        }
    }

    /// What the sources answer the probes for the Scopes in effect in the
    /// window of the query (clauses 4.18 and 5.7.4.4), each walked to its
    /// last page under a budget of its own, as Query Temporal Evolution of
    /// Entities probes them; none when the query carries no Scope query or its
    /// window opens where no Scope set before it can be in force.
    ///
    /// # Errors
    ///
    /// Returns the query's failure when a probe exceeds its budget or the
    /// forwarding failed in this broker's own store.
    pub(super) async fn in_effect_answers(&self, capture: &TemporalCapture<'_>) -> Result<Vec<ForwardedTemporalEntities>, ExecutionResultDetails> {
        let mut answers = Vec::new();
        for reading in [InEffectReading::Placed, InEffectReading::Deletion] {
            let budget = ResultBudget::new(self.sources.forwarding.result_limits());
            let forwarded = self
                .sources
                .forwarding
                .forward_in_effect_probe(
                    &self.sources.live_target,
                    forwarded_request(capture, (capture.params, capture.split), SourcePaging::Walk(&budget), SourceReach::Every),
                    reading,
                )
                .await;
            answers.extend(forwarded_outcome(capture, forwarded)?.results);
        }
        Ok(answers)
    }
}

/// The forwarding of a query under a `splitEntities` to the registrations of
/// `reach` that `capture` matches, read as `paging` says.
pub(super) fn forwarded_request<'r>(
    capture: &'r TemporalCapture<'_>,
    (client_query, split): (&'r TemporalQueryParameters, SplitEntities),
    paging: SourcePaging<'r>,
    reach: SourceReach<'r>,
) -> ForwardTemporalQueryRequest<'r> {
    ForwardTemporalQueryRequest {
        client_query,
        split,
        context: capture.context,
        operation: ForwardingOperation::QueryTemporalEntity,
        triggering: TriggeringRequest::default(),
        csf: capture.filters.csf(),
        geo: capture.filters.geo(),
        mode_filter: CsrModeFilter::All,
        reach,
        entity_map: EntityMapInUse::None,
        paging,
        refused: RefusedAggregate::Reported,
    }
}

/// What the sources answered a forwarding with.
///
/// # Errors
///
/// Returns the query's failure when the answers exceed their budget or the
/// forwarding failed in this broker's own store; any other failure leaves the
/// capture with no answer.
pub(super) fn forwarded_outcome(
    capture: &TemporalCapture<'_>,
    forwarded: Result<ForwardReadOutcome<ForwardedTemporalEntities>, QueryForwardingError>,
) -> Result<ForwardReadOutcome<ForwardedTemporalEntities>, ExecutionResultDetails> {
    match forwarded {
        Ok(outcome) => Ok(outcome),
        Err(QueryForwardingError::TooManyResults(exceeded)) => Err(failure_detail(classify_result_budget_refusal(&exceeded).into_problem())),
        Err(QueryForwardingError::TooManyInstances(exceeded)) => Err(failure_detail(classify_instance_budget_refusal(&exceeded).into_problem())),
        Err(QueryForwardingError::Federation(error)) => {
            warn!(snapshot_id = %capture.snapshot_id, query_index = capture.index, error = %error, "Snapshot temporal CSR forwarding failed");
            match local_federation_failure(&error) {
                Some(report) => Err(failure_detail(report.into_problem())),
                None => Ok(ForwardReadOutcome::empty()),
            }
        }
    }
}

#[cfg(test)]
impl SourcePass {
    /// The pass the sources answered `answers`, held to a collection of
    /// `entities`.
    pub(super) fn answering(answers: Vec<ForwardedTemporalEntities>, entities: u32) -> SourcePass {
        SourcePass {
            answers,
            read_out: Vec::new(),
            budget: ResultBudget::new(ResultLimits {
                distinct_entities: NonZeroU32::new(entities).expect("a positive limit"),
                source_rows: NonZeroU32::MAX,
            }),
            repeating: Vec::new(),
            failing: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::{source_instance_walk::SourceInstanceWalk, source_pass::SourcePass, split_verdict::SplitVerdict};
    use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage, result_budget::ResultBudgetExceeded};
    use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
    use andromeda_ngsi_ld_entity::document::EntityDocument;
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
    use andromeda_ngsi_ld_model::{
        entity_system_times::EntitySystemTimes,
        registration::forwarding_mode::ForwardingMode,
        temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
    };
    use andromeda_ngsi_ld_query::temporal::{
        contributed_entities::{ContributedEntities, ContributedRendering},
        instance_page::PageDirection,
        window::TimeInterval,
    };
    use andromeda_temporal::split_settlement::SplitSettlement;
    use chrono::DateTime;
    use indexmap::IndexMap;
    use std::num::NonZeroU32;

    fn vehicle(number: u32) -> TemporalHistory {
        let document = EntityDocument::new(
            Some(identifier(number)),
            vec!["https://example.com/Vehicle".parse().expect("a type")],
            None,
            None,
            IndexMap::new(),
        );
        TemporalHistory::Instances(TemporalDocument::new(document, EntitySystemTimes::default(), IndexMap::new()))
    }

    fn answer(numbers: &[u32]) -> ForwardedTemporalEntities {
        ForwardedTemporalEntities {
            registration_id: Some("urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("a valid identifier")),
            mode: ForwardingMode::Inclusive,
            entities: numbers.iter().copied().map(vehicle).collect(),
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
        }
    }

    fn pass(pages: Vec<Vec<ForwardedTemporalEntities>>, entities: u32) -> SourcePass {
        SourcePass::answering(pages.into_iter().flatten().collect(), entities)
    }

    fn identifier(number: u32) -> Identifier {
        format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("a valid identifier")
    }

    #[test]
    fn an_entity_answered_on_several_pages_and_by_several_sources_is_one_entity_of_the_pass() {
        let pass = pass(vec![vec![answer(&[1, 2]), answer(&[2, 3])], vec![answer(&[3, 4])]], 10);

        let mut identifiers: Vec<&str> = pass.identifiers().into_iter().map(Identifier::as_str).collect();
        identifiers.sort_unstable();

        pretty_assertions::assert_eq!(
            identifiers,
            vec![
                "urn:ngsi-ld:Vehicle:1",
                "urn:ngsi-ld:Vehicle:2",
                "urn:ngsi-ld:Vehicle:3",
                "urn:ngsi-ld:Vehicle:4"
            ]
        );
        assert!(pass.holds_entities());
    }

    #[test]
    fn a_pass_whose_sources_answered_no_entity_holds_none() {
        let pass = pass(vec![vec![answer(&[])], vec![answer(&[])]], 10);

        assert!(!pass.holds_entities());
        assert!(pass.identifiers().is_empty());
    }

    /// Clause 4.12: the merged collection is refused only past the entity
    /// limit, so a collection of exactly the limit is admitted.
    #[test]
    fn a_merged_collection_is_admitted_up_to_the_entity_limit_of_the_pass() {
        let pass = pass(vec![vec![answer(&[1])]], 5);

        pretty_assertions::assert_eq!(pass.admit_collection(5), Ok(()));
        pretty_assertions::assert_eq!(
            pass.admit_collection(6),
            Err(ResultBudgetExceeded::DistinctEntities {
                maximum: NonZeroU32::new(5).expect("a positive limit")
            })
        );
    }

    #[test]
    fn a_pass_holds_the_warnings_of_every_answer_on_every_page() {
        let failed = |registration: u32| NgsiLdWarning::new(WarnCode::MiscellaneousWarning, format!("registration {registration} did not respond"));
        let warned = |registration: u32| ForwardedTemporalEntities {
            warnings: vec![failed(registration)],
            ..answer(&[])
        };
        let pass = pass(vec![vec![answer(&[1]), warned(1)], vec![warned(2)]], 10);

        pretty_assertions::assert_eq!(pass.warnings().cloned().collect::<Vec<_>>(), vec![failed(1), failed(2)]);
    }

    /// The entities each answer of `pass` holds, in order.
    fn held(pass: SourcePass) -> Vec<Vec<Identifier>> {
        pass.into_answers()
            .iter()
            .map(|answer| answer.entities.iter().filter_map(TemporalHistory::id).cloned().collect())
            .collect()
    }

    /// A settled pass holds nothing an earlier page of it answered, and its
    /// repeating sources are asked no further.
    #[test]
    fn a_settled_pass_leaves_out_what_an_earlier_page_answered() {
        let mut pass = pass(vec![vec![answer(&[1, 2])], vec![answer(&[1, 3])]], 10);
        pass.repeating = vec![identifier(9)];
        let mut walk = SourceInstanceWalk::new(TimeInterval::After(DateTime::UNIX_EPOCH), TimeProp::Observed, None);

        pass.settle(&mut walk);

        pretty_assertions::assert_eq!(walk.stopped(), [identifier(9)]);
        pretty_assertions::assert_eq!(held(pass), vec![vec![identifier(1), identifier(2)], vec![identifier(3)]]);
    }

    /// A source that cut its answer short is told by it, but for one that repeats a
    /// page. What it answered apart is part of the pass and is trimmed no more.
    #[test]
    fn a_pass_holds_what_a_source_answered_apart() {
        let cut = |number: u32| ForwardedTemporalEntities {
            registration_id: Some(identifier(number)),
            partial_pages: vec![PartialPage::Ranged(
                "DateTime 2024-01-01T00:00:00Z-2024-01-02T00:00:00Z/*".parse().expect("a valid content range"),
            )],
            ..answer(&[number])
        };
        let mut pass = pass(vec![vec![cut(1), cut(2), answer(&[3])], vec![cut(1)]], 10);
        pass.repeating = vec![identifier(2)];
        pretty_assertions::assert_eq!(pass.cut_short(PageDirection::Forward), [identifier(1)]);

        let taken = pass.take_answers_of(&[identifier(1)]);
        pretty_assertions::assert_eq!((taken.len(), pass.answers_of(&identifier(1)).count()), (2, 0));
        pass.hold_read_out(taken);
        let mut walk = SourceInstanceWalk::new(TimeInterval::After(DateTime::UNIX_EPOCH), TimeProp::Observed, None);
        pass.settle(&mut walk);

        pretty_assertions::assert_eq!(pass.identifiers().len(), 3);
        pretty_assertions::assert_eq!(
            held(pass),
            vec![vec![identifier(2)], vec![identifier(3)], vec![identifier(1)], vec![identifier(1)]]
        );
    }

    /// Clause 5.7.4.4: the filters are judged over every part the sources
    /// answered, and leave out every part of an entity they drop.
    #[test]
    fn a_pass_leaves_out_every_part_of_an_entity_the_filters_dropped() {
        let mut pass = pass(vec![vec![answer(&[1, 2])], vec![answer(&[1, 3])]], 10);
        pretty_assertions::assert_eq!(pass.answered_documents().count(), 4);
        let verdict = SplitVerdict::new(
            ContributedEntities::new([identifier(1), identifier(2), identifier(3)], ContributedRendering::Local),
            SplitSettlement {
                retained: [identifier(2), identifier(3)].into_iter().collect(),
                ..SplitSettlement::default()
            },
        );

        pass.keep_selected(&verdict);

        pretty_assertions::assert_eq!(held(pass), vec![vec![identifier(2)], vec![identifier(3)]]);
    }
}
