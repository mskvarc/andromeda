//! One explicit page of a source's answer to a temporal query, for a consumer
//! that pages through the sources itself (clauses 4.12 and 6.3.10).

use crate::{
    FederationService,
    incomplete_answer::{IncompleteReason, incomplete_answer},
    linked_pages::LinkedPages,
    outcome::ForwardGetOutcome,
    read_fan_out::SourceAnswer,
    received_temporal_answer::ReceivedTemporalAnswer,
    result_budget::{ResultBudget, ResultBudgetExceeded},
    source_continuation::SourceContinuation,
    source_walk::{ReadPage, WalkedAnswer},
};
use andromeda_ngsi_ld_model::{received::ContextualEntity, registration::ContextSourceRegistration};

/// One page a source answered, read.
pub(crate) struct ExplicitPage {
    /// What the page was read into.
    answer: ReceivedTemporalAnswer<ContextualEntity>,
    /// How many elements the page carried, as [`ReadPage::sent`] counts them.
    sent: usize,
    /// Where the answer continues after the page.
    continuation: SourceContinuation,
}

impl ExplicitPage {
    /// Read the page `outcome` fetched from the source of `registration`; `None`
    /// for a 404, which contributes nothing (clause 6.3.17). One for a page the
    /// source had named, as `linked` says, leaves its answer incomplete, and is
    /// reported.
    pub(crate) fn read(registration: &ContextSourceRegistration, outcome: ForwardGetOutcome, linked: &LinkedPages) -> Option<ExplicitPage> {
        let (outcome, continuation) = match outcome {
            ForwardGetOutcome::Success(response) => {
                // clone: the page keeps where it continues past the response it is read from
                let continuation = response.continuation.clone();
                (ForwardGetOutcome::Success(response), continuation)
            }
            ForwardGetOutcome::NotFound(mut warnings) => {
                if linked.follow(&registration.id) {
                    warnings.push(incomplete_answer(&registration.id, IncompleteReason::NextPageGone));
                }
                (ForwardGetOutcome::NotFound(warnings), SourceContinuation::Complete)
            }
            failure @ (ForwardGetOutcome::ErrorStatus(_) | ForwardGetOutcome::Transport(_) | ForwardGetOutcome::LoopDetected) => {
                (failure, SourceContinuation::Complete)
            }
        };
        let ReadPage { answer, sent } = FederationService::received_temporal_answer(registration, outcome);
        Some(ExplicitPage {
            answer: answer?,
            sent,
            continuation,
        })
    }
}

/// The pages every source answered, each charged to `budget` as a walk charges
/// its pages: every element the source sent as a row, and the entities it named
/// as entities (clause 4.12). The page each names next is taken into `linked`.
///
/// # Errors
///
/// Returns [`ResultBudgetExceeded`] once everything charged to `budget`, by
/// these pages and every earlier one of the request, exceeds it.
pub(crate) fn charged_pages(
    received: Vec<SourceAnswer<ExplicitPage>>,
    budget: &ResultBudget,
    linked: &mut LinkedPages,
) -> Result<Vec<SourceAnswer<ReceivedTemporalAnswer<ContextualEntity>>>, ResultBudgetExceeded> {
    received
        .into_iter()
        .map(
            |SourceAnswer {
                 registration,
                 mode,
                 standing,
                 entry,
             }| {
                let entry = match entry {
                    Some(ExplicitPage { answer, sent, continuation }) => {
                        budget.charge_page(sent, answer.entities.iter().map(ReceivedTemporalAnswer::identifier))?;
                        linked.note(&registration, continuation);
                        Some(answer)
                    }
                    None => None,
                };
                Ok(SourceAnswer {
                    registration,
                    mode,
                    standing,
                    entry,
                })
            },
        )
        .collect()
}
