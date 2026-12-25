//! How far into a context source's paged answer a walk has read, and the page it asks
//! for next (clauses 5.5.9.1 and 6.3.10).

use crate::{answer_pages::AnswerPages, source_walk::WalkedAnswer};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::query::body::Query;
use std::collections::HashSet;
use url::Url;

/// The request that fetches the next page of a source's answer.
pub(crate) enum NextPage {
    /// A GET to the page the source's `next` pointer names.
    Pointer(Url),
    /// The POST batch query again, starting where the answer so far ends.
    Offset {
        /// The URL of the first page, whose `offset` is replaced.
        url: Url,
        /// The `Query` body every page repeats.
        body: Box<Query>,
    },
}

/// One page a walk requested: the page a `next` pointer named, or the page of
/// a batch query starting at an offset.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum RequestedPage {
    /// The page a source's `next` pointer names.
    Pointer(Url),
    /// The page of a batch query starting after this many elements.
    Offset(u64),
}

/// How far into a source's answer the walk has read, counted in the elements
/// the source sent (including any the broker then discards, such as an
/// expired entity (clause 5.7.2.4)), because that is what the source's own
/// `offset` counts.
#[derive(Default)]
pub(crate) struct AnswerPosition {
    /// Elements the source has sent so far.
    pub(crate) elements: u64,
    /// The pages already requested, so a source pointing back at one of them
    /// cannot keep the walk going forever.
    requested: HashSet<RequestedPage>,
    /// The identifiers gathered so far, so an offset walk over a source that
    /// ignores `offset` (answering the same entities again) ends instead of
    /// gathering them forever.
    gathered: HashSet<Identifier>,
    /// How many pages in a row, the last one among them, held no element.
    pub(crate) empty_pages: u32,
}

impl AnswerPosition {
    /// Advance past a page of `elements` elements.
    pub(crate) fn advance(&mut self, elements: usize) {
        self.empty_pages = if elements == 0 { self.empty_pages.saturating_add(1) } else { 0 };
        self.elements = self.elements.saturating_add(u64::try_from(elements).unwrap_or(u64::MAX));
    }

    /// Keep the elements of one page the walk has not gathered before: a
    /// source whose order shifted between two pages can answer one entity on
    /// both, and it is one entity of the source's answer. An element naming no
    /// entity cannot be matched against another and is kept, and so is every element
    /// of an answer whose `pages` each hold more of one entity.
    pub(crate) fn fresh<A: WalkedAnswer>(&mut self, elements: Vec<A::Element>, pages: AnswerPages) -> Vec<A::Element> {
        if pages == AnswerPages::Instances {
            return elements;
        }
        elements
            .into_iter()
            .filter(|element| A::identifier(element).is_none_or(|id| self.gathered.insert(id)))
            .collect()
    }

    /// Whether every entity of `named` is gathered, so that no page can add another.
    pub(crate) fn holds_all(&self, named: Option<&[Identifier]>) -> bool {
        named.is_some_and(|named| named.iter().all(|id| self.gathered.contains(id)))
    }

    /// Record `request`, answering `false` when it names a page already
    /// requested.
    pub(crate) fn first_request_of(&mut self, request: &NextPage) -> bool {
        let page = match request {
            NextPage::Pointer(url) => RequestedPage::Pointer(url.clone()), // clone: the set remembers the page the request still sends
            NextPage::Offset { .. } => RequestedPage::Offset(self.elements),
        };
        self.requested.insert(page)
    }
}
