//! What the pages of a Context Source's answer are of, and so which of its `next`
//! pointers a walk follows (clauses 5.5.9.1 and 6.3.10).
//!
//! An Entity Array is paged by its entities, and its pointer names the entities that
//! follow. The answer to a retrieval holds one entity, so what a pointer leads on to
//! is the rest of its instances. A page that names in its `Content-Range` the instant
//! it stopped at says the same: the rest of the window is asked for from there, which
//! needs nothing but the parameters clause 6.3.10 has every source read. Following
//! the pointer too would read the rest once more for every page of it, whether the
//! pointer names another window or a cursor. A page that names no such instant leaves
//! the pointer as the one way on, and what it leads to is more of the same entity.

use crate::partial_page::PartialPage;

/// What the pages of an answer are of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnswerPages {
    /// Entities of the Entity Array a query is answered with.
    Entities,
    /// Instances of the one entity retrieved.
    Instances,
}

impl AnswerPages {
    /// Whether what follows a page cut as `partial_page` says is asked for by the
    /// window that is left, so that no pointer of it is followed.
    pub(crate) const fn go_on_by_window(self, partial_page: Option<&PartialPage>) -> bool {
        match (self, partial_page) {
            (AnswerPages::Instances, Some(PartialPage::Ranged(_))) => true,
            (AnswerPages::Instances, Some(PartialPage::Unranged) | None) | (AnswerPages::Entities, _) => false,
        }
    }
}
