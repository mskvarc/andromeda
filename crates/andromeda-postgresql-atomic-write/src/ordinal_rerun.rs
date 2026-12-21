//! Running a commit once more with absolute ordinals when the ordinal ceiling
//! refused it.
//!
//! An update states the ordinals of the rows it keeps relative to the stored
//! ones, so a deletion moves no row and an Entity's ordinals keep their gaps.
//! An Entity that takes an append after each removal climbs by one ordinal per
//! write, and the ceiling refuses its row once one reaches 2^30. The refused
//! transaction leaves nothing behind, like one rolled back under contention,
//! so the identical commit runs once more with every kept row of every
//! updated Entity restated at its written position, which brings each
//! Entity's ordinals back to 0 to n - 1. Every position lies below the
//! Entity's number of instances, so the ceiling refusing that run is a broken
//! store invariant. Each run keeps its own budget of reruns under contention.

use crate::{attempt_failure::AttemptFailure, commit_refusal::context_store};
use andromeda_context_commit::error::CommitError;
use andromeda_postgresql_context_store::{current_attribute::row_edit::Ordinals, error::ContextStoreError, store_invariant::StoreInvariant};

/// Run `attempt` with relative ordinals, and once more with absolute ones
/// when it ends in [`AttemptFailure::OrdinalsExhausted`]; that run ending
/// there again is [`exhausted_at_positions`].
pub(crate) async fn rerun_with_absolute_ordinals<T, F>(mut attempt: impl FnMut(Ordinals) -> F) -> Result<T, AttemptFailure>
where
    F: Future<Output = Result<T, AttemptFailure>>,
{
    match attempt(Ordinals::Relative).await {
        Err(AttemptFailure::OrdinalsExhausted) => {
            tracing::debug!("atomic context commit refused for exhausted attribute ordinals; running it again with absolute ordinals");
            match attempt(Ordinals::Absolute).await {
                Err(AttemptFailure::OrdinalsExhausted) => Err(AttemptFailure::Failed(exhausted_at_positions())),
                settled @ (Ok(_) | Err(AttemptFailure::Refused(_) | AttemptFailure::Failed(_))) => settled,
            }
        }
        settled @ (Ok(_) | Err(AttemptFailure::Refused(_) | AttemptFailure::Failed(_))) => settled,
    }
}

/// The failure of a commit the ordinal ceiling refused with every row restated
/// at its written position.
#[track_caller]
pub(crate) fn exhausted_at_positions() -> CommitError {
    context_store(ContextStoreError::Invariant(StoreInvariant::OrdinalsExhaustedAtPositions))
}

#[cfg(test)]
mod tests {
    use crate::{
        attempt_failure::{AttemptFailure, RefusedWrite},
        contention_retry::{CONTENDED_COMMIT_RETRY, rerun_while_contended},
        ordinal_rerun::rerun_with_absolute_ordinals,
    };
    use andromeda_context_commit::{error::CommitError, submission_refusal::SubmissionRefusal};
    use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
    use andromeda_postgresql_context_store::current_attribute::row_edit::Ordinals;
    use std::{cell::RefCell, future::ready};

    /// One run of an attempt that ends in `relative` with relative ordinals
    /// and in `absolute` with absolute ones, recording the ordinals of every
    /// run.
    fn run(
        ordinals: Ordinals,
        runs: &RefCell<Vec<Ordinals>>,
        relative: fn() -> Result<u32, AttemptFailure>,
        absolute: fn() -> Result<u32, AttemptFailure>,
    ) -> Result<u32, AttemptFailure> {
        runs.borrow_mut().push(ordinals);
        match ordinals {
            Ordinals::Relative => relative(),
            Ordinals::Absolute => absolute(),
        }
    }

    #[tokio::test]
    async fn a_commit_refused_for_exhausted_ordinals_runs_again_with_absolute_ordinals() {
        let runs = RefCell::new(Vec::new());
        let outcome = rerun_with_absolute_ordinals(|ordinals| ready(run(ordinals, &runs, || Err(AttemptFailure::OrdinalsExhausted), || Ok(7)))).await;
        assert!(matches!(outcome, Ok(7)), "{outcome:?}");
        pretty_assertions::assert_eq!(runs.into_inner(), vec![Ordinals::Relative, Ordinals::Absolute]);
    }

    /// Every position lies below the Entity's number of instances, so the
    /// bound refusing them is the store breaking its own contract.
    #[tokio::test]
    async fn a_second_refusal_for_exhausted_ordinals_is_an_invariant_failure() {
        let runs = RefCell::new(Vec::new());
        let outcome = rerun_with_absolute_ordinals(|ordinals| {
            ready(run(
                ordinals,
                &runs,
                || Err(AttemptFailure::OrdinalsExhausted),
                || Err(AttemptFailure::OrdinalsExhausted),
            ))
        })
        .await;
        assert!(
            matches!(
                outcome,
                Err(AttemptFailure::Failed(CommitError::Persistence(PersistenceFailure::ContractBroken)))
            ),
            "{outcome:?}"
        );
        pretty_assertions::assert_eq!(runs.into_inner(), vec![Ordinals::Relative, Ordinals::Absolute]);
    }

    #[tokio::test]
    async fn a_commit_the_bound_does_not_refuse_runs_once_with_relative_ordinals() {
        let runs = RefCell::new(Vec::new());
        let refused = || {
            Err(AttemptFailure::Refused(Box::new(RefusedWrite {
                entity_id: "urn:ngsi-ld:A".parse().expect("a valid entity URI"),
                refusal: SubmissionRefusal::RelationshipMissingObject,
            })))
        };
        let outcome = rerun_with_absolute_ordinals(|ordinals| ready(run(ordinals, &runs, refused, || Ok(7)))).await;
        assert!(matches!(outcome, Err(AttemptFailure::Refused(_))), "{outcome:?}");
        pretty_assertions::assert_eq!(runs.into_inner(), vec![Ordinals::Relative]);
    }

    /// The run with absolute ordinals starts a contention budget of its own,
    /// so a commit contended up to its budget in each run still lands.
    #[tokio::test(start_paused = true)]
    async fn each_run_keeps_its_own_contention_budget() {
        let contended = CONTENDED_COMMIT_RETRY.attempts.get() - 1;
        let runs = RefCell::new(Vec::new());
        let outcome = rerun_with_absolute_ordinals(|ordinals| {
            let runs = &runs;
            rerun_while_contended(move || {
                runs.borrow_mut().push(ordinals);
                let earlier = u32::try_from(runs.borrow().iter().filter(|run| **run == ordinals).count()).expect("a small count");
                ready(match (ordinals, earlier > contended) {
                    (Ordinals::Relative | Ordinals::Absolute, false) => Err(AttemptFailure::Failed(CommitError::TransactionContended)),
                    (Ordinals::Relative, true) => Err(AttemptFailure::OrdinalsExhausted),
                    (Ordinals::Absolute, true) => Ok(7),
                })
            })
        })
        .await;
        assert!(matches!(outcome, Ok(7)), "{outcome:?}");
        pretty_assertions::assert_eq!(
            runs.into_inner().len(),
            2 * usize::try_from(CONTENDED_COMMIT_RETRY.attempts.get()).expect("a small count")
        );
    }
}
