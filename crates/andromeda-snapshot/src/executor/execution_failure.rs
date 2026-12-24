//! The failures only a Snapshot capture meets, and the problem each is
//! recorded as (clause 5.2.42).
//!
//! A query a Snapshot runs fails, for the most part, as the same query fails
//! through the API: those failures are classified as the API classifies them.
//! What is left is the capture's own: reading the query's whole result, and
//! writing it into the Snapshot. A failure of the capture itself is an
//! `InternalError`.
//!
//! A Context Source that fails does not fail the query, since the API answers
//! without it and reports it in a warning, and so does a source whose answers to
//! the rest of the window lead no further. A partial answer that names no instant
//! to read it on from fails the query, since clause 5.16.1.4 retrieves every page
//! and the rest of that answer cannot be retrieved. So does a history cut short
//! that a filter over whole entities is to judge. Clause 6.3.17 names no type for
//! either, and binds 502 only to the failure of the single source of an exclusive
//! or redirect registration, so it is recorded as the `BadGateway` 502 Andromeda
//! answers that single source's failure with.

use crate::{error::SnapshotError, executor::instance_walk::WalkRefusal};
use andromeda_context_commit::error::CommitError;
use andromeda_entity::error::EntityError;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::rendering::instant_text};
use andromeda_ngsi_ld_problem_details::{
    error_type::NgsiLdErrorType,
    problem_detail::{ProblemClassification, ProblemDetail},
};
use andromeda_ngsi_ld_representation::attribute_nesting::AttributeNestingExceeded;
use andromeda_temporal::error::TemporalError;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// A failure that becomes the problem detail of an execution result
/// (clause 5.2.42), borrowing the typed error it reports.
///
/// The causes are borrowed for the moment the detail is rendered, so they are
/// not `source`s: an error source must be `'static`.
#[derive(Debug, Error)]
pub(super) enum ExecutionFailure<'error> {
    /// The preparation ended in a failure that recurs, so every query reports it.
    #[error("Snapshot preparation failed: {cause}")]
    Preparation {
        /// The failure that ended the preparation.
        cause: &'error SnapshotError,
    },
    /// A matching local entity is stored in a form this broker no longer reads,
    /// so a capture without it would not be the result of the query.
    #[error("the stored entity {id} matched the query but does not read back")]
    UnreadableEntity {
        /// The entity that does not read back.
        id: &'error Identifier,
    },
    /// A Context Source answered an entity nested deeper than the Snapshot
    /// may store.
    #[error("an entity a Context Source answered cannot be captured: {cause}")]
    UncapturableSourceEntity {
        /// The nesting limit the entity passed.
        cause: &'error AttributeNestingExceeded,
    },
    /// The captured states could not be turned into branch writes.
    #[error("failed to read results: {cause}")]
    ReadResults {
        /// The failure encoding a captured state.
        cause: &'error CommitError,
    },
    /// The entities the branch holds of an earlier query could not be read
    /// back.
    #[error("failed to read the entities the Snapshot holds: {cause}")]
    ReadHeldEntities {
        /// The failure reading them.
        cause: &'error EntityError,
    },
    /// The branch could not store the captured entities.
    #[error("failed to store results: {cause}")]
    StoreResults {
        /// The failure committing to the branch.
        cause: &'error CommitError,
    },
    /// The branch holds a later instant for captured entities than every
    /// attempt to store them was stamped at (clause 4.8).
    #[error("{count} captured entities are held by the Snapshot at a later instant than every attempt to store them")]
    PredatedResults {
        /// How many captured entities were not stored.
        count: usize,
    },
    /// The temporal query asked for aggregates, which are no instances local
    /// operations could be executed on (clause 5.16.1.4).
    #[error(
        "a Snapshot holds no aggregates: it stores the instances a temporal query retrieves, and one with aggrMethods or aggrPeriodDuration retrieves none"
    )]
    AggregatedRepresentation,
    /// The rest of a partial answer of the broker's own history cannot be read.
    #[error(transparent)]
    LocalWalkRefused(WalkRefusal),
    /// The rest of a partial answer a Context Source gave cannot be read.
    #[error(transparent)]
    SourceWalkRefused(WalkRefusal),
    /// A Context Source answered the history a filter is to judge no further than an
    /// instant of the window, however it was asked for the rest. It carries fewer of the
    /// instances one attribute holds there than it holds, counts those on the inclusive
    /// lower bound into its page, or answers part after part of a window without an end.
    #[error(
        "a context source answers its history up to {} and no further, so the filter of the query cannot be applied to the whole of it",
        instant_text(*at)
    )]
    SourceHistoryCutShort {
        /// The instant its history is known up to.
        at: DateTime<Utc>,
    },
    /// The temporal query's pages ran past the offsets a Context Source can be
    /// asked for.
    #[error("the temporal query's pages ran past the offsets a Context Source can be asked for")]
    OffsetOverflow,
    /// The branch could not store the captured temporal evolutions.
    #[error("failed to store temporal results: {cause}")]
    StoreTemporalResults {
        /// The failure recording the history.
        cause: &'error TemporalError,
    },
}

impl ExecutionFailure<'_> {
    /// The clause 5.5.2 category, or the 502 binding, the failure is recorded
    /// as.
    ///
    /// A source whose partial answer cannot be read on is recorded as the
    /// `BadGateway` 502 Andromeda answers the failure of a single registered
    /// source with (clause 6.3.17), and an aggregated representation is an
    /// operation a Snapshot does not support. The rest are failures of the
    /// capture itself.
    pub(super) const fn classification(&self) -> ProblemClassification {
        match self {
            ExecutionFailure::SourceWalkRefused(WalkRefusal::Stalled { .. } | WalkRefusal::Unpositioned) | ExecutionFailure::SourceHistoryCutShort { .. } => {
                ProblemClassification::BadGateway
            }
            ExecutionFailure::AggregatedRepresentation => ProblemClassification::Category(NgsiLdErrorType::OperationNotSupported),
            ExecutionFailure::Preparation { .. }
            | ExecutionFailure::UnreadableEntity { .. }
            | ExecutionFailure::UncapturableSourceEntity { .. }
            | ExecutionFailure::ReadResults { .. }
            | ExecutionFailure::ReadHeldEntities { .. }
            | ExecutionFailure::StoreResults { .. }
            | ExecutionFailure::PredatedResults { .. }
            | ExecutionFailure::LocalWalkRefused(WalkRefusal::Stalled { .. } | WalkRefusal::Unpositioned)
            | ExecutionFailure::OffsetOverflow
            | ExecutionFailure::StoreTemporalResults { .. } => ProblemClassification::Category(NgsiLdErrorType::InternalError),
        }
    }

    /// The problem the query's execution result reports.
    pub(super) fn problem(&self) -> ProblemDetail {
        ProblemDetail::from_classification(self.classification(), self.to_string())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        error::SnapshotError,
        executor::{execution_failure::ExecutionFailure, instance_walk::WalkRefusal},
        snapshot_invariant::SnapshotInvariant,
    };
    use andromeda_context_commit::error::CommitError;
    use andromeda_entity::error::EntityError;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
    use andromeda_ngsi_ld_representation::attribute_nesting::{AttributeNestingExceeded, AttributeNestingLimit};
    use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
    use andromeda_temporal::error::TemporalError;
    use chrono::DateTime;
    use pretty_assertions::assert_eq;
    use std::num::NonZeroUsize;

    /// The type and status the problem of `failure` carries.
    fn recorded(failure: &ExecutionFailure<'_>) -> (String, u16) {
        let problem = failure.problem();
        (problem.classification().type_iri().as_str().to_owned(), problem.status_code().as_u16())
    }

    fn stalled() -> WalkRefusal {
        WalkRefusal::Stalled { at: DateTime::UNIX_EPOCH }
    }

    /// A Context Source whose partial temporal answer cannot be read on is
    /// recorded as the `BadGateway` 502 Andromeda answers a failed single
    /// source with (clause 6.3.17); the broker's own answer failing so is the
    /// capture's `InternalError`.
    #[test]
    fn a_partial_answer_that_cannot_be_read_on_is_the_fault_of_whoever_gave_it() {
        for refusal in [stalled(), WalkRefusal::Unpositioned] {
            assert_eq!(
                recorded(&ExecutionFailure::SourceWalkRefused(refusal)),
                ("https://uri.etsi.org/ngsi-ld/errors/BadGateway".to_owned(), 502),
                "{refusal}"
            );
            assert_eq!(
                recorded(&ExecutionFailure::LocalWalkRefused(refusal)),
                (NgsiLdErrorType::InternalError.type_iri().as_str().to_owned(), 500),
                "{refusal}"
            );
        }
        assert_eq!(
            recorded(&ExecutionFailure::SourceHistoryCutShort { at: DateTime::UNIX_EPOCH }),
            ("https://uri.etsi.org/ngsi-ld/errors/BadGateway".to_owned(), 502)
        );
    }

    /// Clause 5.5.2: an aggregated temporal representation records no instance
    /// a Snapshot could capture, a 422 `OperationNotSupported`.
    #[test]
    fn an_aggregated_representation_is_operation_not_supported() {
        assert_eq!(
            recorded(&ExecutionFailure::AggregatedRepresentation),
            (NgsiLdErrorType::OperationNotSupported.type_iri().as_str().to_owned(), 422)
        );
    }

    /// Clause 5.5.2: a failure of the capture itself is an `InternalError`
    /// during the operation execution, a 500.
    #[test]
    fn a_failure_of_the_capture_itself_is_an_internal_error() {
        let identifier = "urn:ngsi-ld:Vehicle:1".parse::<Identifier>().expect("a valid identifier");
        let nesting = AttributeNestingExceeded {
            attribute: "https://example.org/reading".parse().expect("an attribute name"),
            limit: AttributeNestingLimit::new(NonZeroUsize::MIN),
        };
        let commit = CommitError::Persistence(PersistenceFailure::StatementRejected);
        let entity = EntityError::Persistence(PersistenceFailure::StatementRejected);
        let temporal = TemporalError::Persistence(PersistenceFailure::StatementRejected);
        let preparation = SnapshotError::from(SnapshotInvariant::QuotaWithoutEvictable);
        for failure in [
            ExecutionFailure::Preparation { cause: &preparation },
            ExecutionFailure::UnreadableEntity { id: &identifier },
            ExecutionFailure::UncapturableSourceEntity { cause: &nesting },
            ExecutionFailure::ReadResults { cause: &commit },
            ExecutionFailure::ReadHeldEntities { cause: &entity },
            ExecutionFailure::StoreResults { cause: &commit },
            ExecutionFailure::PredatedResults { count: 2 },
            ExecutionFailure::OffsetOverflow,
            ExecutionFailure::StoreTemporalResults { cause: &temporal },
        ] {
            assert_eq!(
                recorded(&failure),
                (NgsiLdErrorType::InternalError.type_iri().as_str().to_owned(), 500),
                "{failure}"
            );
        }
    }

    /// The problem's detail is the failure's own text.
    #[test]
    fn the_problem_detail_is_the_failure_text() {
        let failure = ExecutionFailure::OffsetOverflow;
        assert_eq!(failure.problem().detail(), failure.to_string());
    }
}
