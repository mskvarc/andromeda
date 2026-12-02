//! The leading branch of a gated page as the page reads it: the index entries
//! bounding a term's candidates and the keys the branch narrows to, taken
//! from the CTE the term's read after the walks stores when that CTE holds
//! every candidate an open branch can have.

use crate::gated_reads::{IndexRead, LeadingRead};
use andromeda_postgresql_query::one_time_gate::candidates::Candidates;
use andromeda_postgresql_schema::current::Entities;
use andromeda_postgresql_seaquery::pg_array::array_of_subquery;
use sea_query::{Condition, SelectStatement, SimpleExpr};

/// A read a gated page tries before its walks, as its leading branch reads
/// it.
pub(crate) struct LeadingBranch {
    /// The index entries bounding the candidates, unbounded, as `SELECT * …`.
    pub(crate) entries: SelectStatement,
    /// The candidates as one `bigint` array: the keys the CTE of the term's
    /// trailing read stores, in the form it stores them, when it holds every
    /// candidate an open branch can have ([`LeadingBranch::of_term`]), else
    /// `ARRAY(<candidates>)`, unbounded.
    pub(crate) keys: SimpleExpr,
    /// Every filter the candidates do not answer, which the branch sorts the
    /// candidates under.
    pub(crate) narrowed: Condition,
}

impl LeadingBranch {
    /// The branch of `read`, which reads its own candidates.
    pub(crate) fn reading(read: LeadingRead) -> LeadingBranch {
        let LeadingRead { entries, candidates, narrowed } = read;
        LeadingBranch {
            entries,
            keys: array_of_subquery(candidates),
            narrowed,
        }
    }

    /// The branch of a term whose trailing read is `read`, storing its
    /// candidates as `stored`, on a page whose short walk is `short`
    /// Entities long: it takes the keys `stored` holds, as `read` stores
    /// them, when the read's bound admits `short` candidates, else every
    /// candidate.
    ///
    /// A leading branch opens only when its term's entries number at most
    /// `short`, and the entries bound the candidates from above, so the
    /// candidates of an open branch number at most `short`: a read whose
    /// bound admits as many holds every one of them in its CTE.
    pub(crate) fn of_term(entries: SelectStatement, read: &IndexRead, stored: Candidates, narrowed: Condition, short: u64) -> LeadingBranch {
        let keys = if read.bound.admits(short) {
            stored.array(read.form(), Entities::EntityKey)
        } else {
            // clone: the trailing read takes the same candidates under its own bound
            array_of_subquery(read.candidates.clone())
        };
        LeadingBranch { entries, keys, narrowed }
    }
}
