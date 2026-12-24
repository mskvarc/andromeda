//! Where the answers of the sources of a read of one explicit page go on (clauses
//! 5.5.9.1 and 6.3.10).
//!
//! Clause 5.5.9.1 gives a client a pointer to the following page for as long as
//! there is one, and may leave any entity count behind it: a page shorter than
//! was asked for, or an empty one, says nothing of the end. The pointer can be
//! "completely opaque" (clause 5.5.9.2), so the page it names is asked for as it
//! is named. A consumer that pages through the sources itself asks for these
//! instead of an offset, which a source that caps its pages lower than asked
//! would answer from past what it left out.
//!
//! A pointer the broker doesn't follow says that the answer goes on all the same, as
//! that of a source behind a proxy whose address it writes. The page after is then
//! asked for by an offset, past as many elements as the source sent and not as many as
//! it was asked for.
//!
//! A source that cut its answer short goes on over the rest of the window, which a
//! consumer asks for from its first page on. No pointer names that page, but the
//! source has said that there is one.

use crate::read_fan_out::ForwardedRead;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::collections::HashMap;
use url::Url;

/// What a source said of the page it is asked for next.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PromisedPage {
    /// It named the page, one for every read that did.
    Named(Vec<Url>),
    /// It cut its answer to the window before short, so it holds a first page of the
    /// rest.
    RestOfWindow,
}

/// What the sources said of the page they are asked for next, for each registration
/// whose source has one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LinkedPages(HashMap<Identifier, PromisedPage>);

impl LinkedPages {
    /// The first pages over the rest of a window, which the sources of `cut_short` said
    /// they have more of.
    pub fn after_a_cut(cut_short: impl IntoIterator<Item = Identifier>) -> LinkedPages {
        LinkedPages(cut_short.into_iter().map(|registration| (registration, PromisedPage::RestOfWindow)).collect())
    }

    /// Take in that the answer to one read of `registration` goes on at `next`.
    pub(crate) fn note(&mut self, registration: &Identifier, next: Url) {
        match self.0.get_mut(registration) {
            Some(PromisedPage::Named(named)) => named.push(next),
            Some(PromisedPage::RestOfWindow) | None => {
                // clone: the pages outlive the answer they were named in
                self.0.insert(registration.clone(), PromisedPage::Named(vec![next]));
            }
        }
    }

    /// Whether the source of `registration` named a page after the one it
    /// answered.
    #[must_use]
    pub fn follow(&self, registration: &Identifier) -> bool {
        matches!(self.0.get(registration), Some(PromisedPage::Named(_)))
    }

    /// Whether the source of `registration` said that it has the page it is asked for.
    pub(crate) fn promise(&self, registration: &Identifier) -> bool {
        self.0.contains_key(registration)
    }

    /// The reads that ask the source of `registration` for the pages it named;
    /// `None` where it named none.
    pub(crate) fn reads_of(&self, registration: &Identifier) -> Option<Vec<ForwardedRead>> {
        match self.0.get(registration)? {
            // clone: each read owns the URL it asks for
            PromisedPage::Named(named) => Some(named.iter().map(|url| ForwardedRead::Get(Ok(url.clone()))).collect()),
            PromisedPage::RestOfWindow => None,
        }
    }
}
