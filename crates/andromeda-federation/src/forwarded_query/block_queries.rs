//! The forwarded queries of one registration, each with the information blocks
//! it was narrowed to (clause 4.3.6.3).

use crate::forwarded_query::ForwardedQuery;
use andromeda_ngsi_ld_model::registration::info::RegistrationInfo;

/// One forwarded query, and the blocks whose part of the request it is.
#[derive(Debug)]
pub(crate) struct BlockQuery {
    /// The query.
    pub(crate) query: ForwardedQuery,
    /// The places of its blocks among those of the registration.
    blocks: Vec<usize>,
}

impl BlockQuery {
    /// The blocks among `information`, those of the registration it was narrowed
    /// by.
    pub(crate) fn information(&self, information: &[RegistrationInfo]) -> Vec<RegistrationInfo> {
        self.blocks.iter().filter_map(|place| information.get(*place)).cloned().collect() // clone: every read carries the blocks it is sent for
    }
}

/// The queries a registration is sent, in the order of the blocks they were
/// narrowed to.
#[derive(Debug, Default)]
pub(crate) struct BlockQueries(Vec<BlockQuery>);

impl BlockQueries {
    /// Take in the query the block at `place` was narrowed to. Two blocks that
    /// cover the same part of the request ask for it once.
    pub(super) fn push(&mut self, query: ForwardedQuery, place: usize) {
        match self.0.iter_mut().find(|known| known.query == query) {
            Some(known) if known.blocks.last() == Some(&place) => {}
            Some(known) => known.blocks.push(place),
            None => self.0.push(BlockQuery { query, blocks: vec![place] }),
        }
    }

    /// The queries with their blocks.
    pub(crate) fn into_block_queries(self) -> Vec<BlockQuery> {
        self.0
    }

    /// The queries alone.
    pub(crate) fn into_queries(self) -> impl Iterator<Item = ForwardedQuery> {
        self.0.into_iter().map(|known| known.query)
    }
}
