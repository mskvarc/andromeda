//! One explicit page of a source's answer to a temporal query, for a consumer
//! that pages through the sources itself (clauses 4.12 and 6.3.10).

use crate::{
    FederationService,
    forwarding_url::{offset_of, with_offset},
    incomplete_answer::{IncompleteReason, incomplete_answer},
    linked_pages::LinkedPages,
    not_found_answer::NotFoundAnswer,
    outcome::ForwardGetOutcome,
    read_fan_out::SourceAnswer,
    received_temporal_answer::ReceivedTemporalAnswer,
    result_budget::{ResultBudget, ResultBudgetExceeded},
    source_continuation::SourceContinuation,
    source_walk::{ReadPage, WalkedAnswer},
};
use andromeda_ngsi_ld_model::{received::ContextualEntity, registration::ContextSourceRegistration};
use url::Url;

/// One page a source answered, read.
pub(crate) struct ExplicitPage {
    /// What the page was read into.
    answer: ReceivedTemporalAnswer<ContextualEntity>,
    /// How many elements the page carried, as [`ReadPage::sent`] counts them.
    sent: usize,
    /// The page after it, `None` where the answer ends here or can't be read on.
    next: Option<Url>,
}

impl ExplicitPage {
    /// Read the page `outcome` fetched from the source of `registration`; `None`
    /// for one that contributes nothing. A 404 is one of these (clause 6.3.17), but for
    /// a page the source had said it has, as `linked` says, it leaves the answer
    /// incomplete, and is reported. So is a pointer to a next page that can't be asked
    /// for.
    pub(crate) fn read(registration: &ContextSourceRegistration, mut outcome: ForwardGetOutcome, linked: &LinkedPages) -> Option<ExplicitPage> {
        let continuation = match &mut outcome {
            // clone: the page keeps where it continues past the response it is read from
            ForwardGetOutcome::Success(response) => response.continuation.clone(),
            ForwardGetOutcome::NotFound(NotFoundAnswer { warnings, missing: _ }) => {
                if linked.promise(&registration.id) {
                    warnings.push(incomplete_answer(&registration.id, IncompleteReason::NextPageGone));
                }
                SourceContinuation::Complete
            }
            ForwardGetOutcome::ErrorStatus(_) | ForwardGetOutcome::Transport(_) | ForwardGetOutcome::LoopDetected => SourceContinuation::Complete,
        };
        let ReadPage { answer, sent } = FederationService::received_temporal_answer(registration, outcome);
        let mut answer = answer?;
        let next = match continuation {
            SourceContinuation::Complete => None,
            SourceContinuation::Next(url) => Some(*url),
            SourceContinuation::Unfollowable { reason, answered } => {
                let next = page_after(&answered, sent, linked.follow(&registration.id));
                if next.is_none() {
                    let warning = incomplete_answer(&registration.id, IncompleteReason::Unfollowable(&reason));
                    answer.warnings.push(warning);
                }
                next
            }
        };
        Some(ExplicitPage { answer, sent, next })
    }
}

/// The page after the one `answered` returned, by its offset: past as many elements as
/// the source `sent`, which can be fewer than it was asked for.
///
/// `None` where the page held nothing, and where `answered` says nothing of its place:
/// `is_named` says that the source had named it, and it carries no offset (clause
/// 5.5.9.2).
fn page_after(answered: &Url, sent: usize, is_named: bool) -> Option<Url> {
    let sent = u64::try_from(sent).ok().filter(|sent| *sent > 0)?;
    let from = offset_of(answered).or_else(|| (!is_named).then_some(0))?;
    Some(with_offset(answered, from.checked_add(sent)?))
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
                    Some(ExplicitPage { answer, sent, next }) => {
                        budget.charge_page(sent, answer.entities.iter().map(ReceivedTemporalAnswer::identifier))?;
                        if let Some(next) = next {
                            linked.note(&registration, next);
                        }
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
