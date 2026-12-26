//! The heads of a query page, and the Entities read for them one at a time.
//!
//! A store answers a page whose heads its caller must see first in two reads:
//! the heads of the matching Entities the window selects, with the page's
//! count, and then the stored states of the heads its caller keeps, handed
//! over one Entity at a time in the order of the heads. A caller that drops
//! the lookahead head or a head another page already holds reads no row of
//! it, and a caller that stops part way has no row read past those the store
//! had read ahead by then.

use crate::{
    error::EntityError,
    port::{retrieved_entity::RetrievedEntity, stored_entry::StoredEntry},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::geo::read_through::ReadThrough;
use futures::stream::BoxStream;

/// The store's handle of an Entity's row, meaningful only to the store that
/// answered it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredRow(i64);

impl StoredRow {
    /// The handle `value`, as the store that answers it spells it.
    #[must_use]
    pub const fn new(value: i64) -> StoredRow {
        StoredRow(value)
    }

    /// The handle as the store that answered it spells it.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// One matching Entity of a page: its identifier and its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageHead {
    /// The Entity's identifier.
    pub id: Identifier,
    /// The store's handle of the Entity's row.
    pub row: StoredRow,
}

/// The heads of the matching Entities a window selects, in the order the page
/// presents them, with the clause 6.3.13 count when the query asked for one.
#[derive(Debug)]
pub struct PageHeads {
    /// The heads, in the order the page presents them.
    pub heads: Vec<PageHead>,
    /// The total number of matching entities, present when the query asked
    /// to be counted.
    pub total_count: Option<i64>,
    /// How far the heads reach through the matches past where the page
    /// starts: a page cut from a prefix of an in-memory index's candidates
    /// holds none past the prefix's last candidate.
    pub read_through: ReadThrough,
}

/// The stored states of a page's kept heads, one Entity at a time in the order
/// of the heads, each with its entity-level system times, or its identifier in
/// its place when it does not read back.
///
/// The stream ends with an error when the read fails part way; the Entities
/// before it were read whole.
pub type EntryStream = BoxStream<'static, Result<StoredEntry<RetrievedEntity>, EntityError>>;
