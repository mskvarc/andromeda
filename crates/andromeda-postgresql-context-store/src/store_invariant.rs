//! Conditions the context store's own callers guarantee, and what breaking one
//! looks like.
//!
//! None of these is reachable from client input: each names a contract between
//! two pieces of this adapter, or an identifier it minted itself, and reaching
//! one means the adapter is wrong rather than the data or the database.

use crate::{
    current_attribute::read::row_columns::{RowColumn, RowKey},
    entity::fused_page::ReadPositions,
    result_columns::ColumnDrift,
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_postgresql_context_query::entity_head::EntityHead;
use strum::Display;
use thiserror::Error;

/// A guarded entity write that takes one version expectation per row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display)]
#[strum(serialize_all = "kebab-case")]
pub enum GuardedEntityWrite {
    /// The optimistic update of existing entities.
    Update,
    /// The optimistic delete of existing entities.
    Delete,
}

/// A contract inside the context store that its own caller broke.
#[derive(Debug, Error)]
pub enum StoreInvariant {
    /// A guarded write was handed a different number of `modifiedAt`
    /// expectations than rows to write.
    #[error("entity {write} given {expectations} expectations for {rows} rows")]
    ExpectationCount {
        /// Which guarded write was called.
        write: GuardedEntityWrite,
        /// How many expectations it was handed.
        expectations: usize,
        /// How many rows it was asked to write.
        rows: usize,
    },
    /// A statement that creates Entities was handed a row that keeps its
    /// stored `location` geometry, which an Entity being created does not have.
    #[error("a created entity was staged to keep a location geometry it does not hold")]
    KeptGeometryWithoutStoredRow,
    /// An update returned the `modifiedAt` of the Temporal Evolution its row
    /// held without the types it was recorded under, or the types without the
    /// instant, which the row's evolution check never lets it hold.
    #[error("an updated row held only one of its evolution's modification instant and types")]
    PartialHeldEvolution,
    /// A registration's information rows were built before one of its
    /// declared attribute names was interned.
    #[error("registration information names {name}, which was not interned before its rows were built")]
    InformationNameNotInterned {
        /// The name without a key.
        name: AttributeName,
    },
    /// A registration's information holds more items or selectors than the
    /// ordinal column numbers.
    #[error("registration information position {position} does not fit its ordinal column")]
    InformationPositionOutOfRange {
        /// The position that does not fit.
        position: usize,
    },
    /// A gated page's rows named a step its statement has no branch for.
    #[error("a gated page named step {step}, which none of its branches is")]
    UnknownGatedStep {
        /// The value the rows carried.
        step: i16,
    },
    /// A count of an entity query answered no total, and no count answers one
    /// in its place. Only a count behind a guard of the readings of
    /// `value_object` answers none, and the walk reading every value, run
    /// last, counts every match.
    #[error("an entity count answered no total and no count answers in its place")]
    UnansweredCount,
    /// Counting the registration rows answered a negative number.
    #[error("the registration rows counted {count}, which is no count")]
    NegativeRegistrationCount {
        /// The number the count answered.
        count: i64,
    },
    /// A statement's heads are not selected as their reader reads them.
    #[error("entity heads are not selected as they are read: {0}")]
    HeadColumns(#[from] ColumnDrift<EntityHead>),
    /// A statement's `current_attributes` rows are not selected as their
    /// reader reads them.
    #[error("attribute rows are not selected as they are read: {0}")]
    RowColumns(#[from] ColumnDrift<RowColumn>),
    /// A statement's rows do not carry their Entity's key where their reader
    /// reads it.
    #[error("attribute rows do not carry their entity key as it is read: {0}")]
    RowKeyColumn(#[from] ColumnDrift<RowKey>),
    /// A statement's rows do not carry their head's position and the number
    /// of heads where their reader reads them.
    #[error("page rows do not carry their head positions as they are read: {0}")]
    PositionColumns(#[from] ColumnDrift<ReadPositions>),
    /// The rows of a batch of page Entities assembled into another number of
    /// Entities than they are of, when each head has rows of its own that
    /// arrive together.
    #[error("the rows of a batch of page entities assembled into another number of entities")]
    BatchEntities,
    /// A page read more heads than a page window holds, which its statement's
    /// window never lets it.
    #[error("a page read more heads than a page window holds")]
    HeadCount,
    /// A row of a page whose every row carries its total carried none.
    #[error("a page whose rows carry its total carried none on a row")]
    UncarriedTotal,
    /// The ordinal ceiling refused a write that restated every row at its
    /// written position, which lies below the Entity's number of instances
    /// and so far below the ceiling.
    #[error("the ordinal ceiling refused rows written at their positions")]
    OrdinalsExhaustedAtPositions,
}

#[cfg(test)]
mod tests {
    use crate::store_invariant::{GuardedEntityWrite, StoreInvariant};

    #[test]
    fn an_expectation_count_mismatch_names_the_guarded_write_and_both_counts() {
        let invariant = StoreInvariant::ExpectationCount {
            write: GuardedEntityWrite::Delete,
            expectations: 2,
            rows: 3,
        };
        pretty_assertions::assert_eq!(invariant.to_string(), "entity delete given 2 expectations for 3 rows");
    }

    #[test]
    fn an_unanswered_count_says_no_count_answers_in_its_place() {
        pretty_assertions::assert_eq!(
            StoreInvariant::UnansweredCount.to_string(),
            "an entity count answered no total and no count answers in its place"
        );
    }

    #[test]
    fn an_unknown_gated_step_names_the_value_the_rows_carried() {
        let invariant = StoreInvariant::UnknownGatedStep { step: 7 };
        pretty_assertions::assert_eq!(invariant.to_string(), "a gated page named step 7, which none of its branches is");
    }
}
