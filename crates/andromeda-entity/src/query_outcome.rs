//! The page a store answered a compiled entity query with.

use crate::port::{retrieved_entity::RetrievedEntity, stored_entry::StoredEntry};
use andromeda_ngsi_ld_query::geo::read_through::ReadThrough;

/// The page of matching entities a store read for a compiled query, with the
/// clause 6.3.13 count when the query asked for one.
#[derive(Debug)]
pub struct QueryOutcome {
    /// The stored states of the page's matching entities, each with its
    /// entity-level system times, or its identifier in its place when it does
    /// not read back.
    pub rows: Vec<StoredEntry<RetrievedEntity>>,
    /// The total number of matching entities, present when the query asked
    /// to be counted.
    pub total_count: Option<i64>,
    /// How far the rows reach through the matches past where the page
    /// starts: a page cut from a prefix of an in-memory index's candidates
    /// holds none past the prefix's last candidate.
    pub read_through: ReadThrough,
}
