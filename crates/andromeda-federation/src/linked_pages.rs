//! The next pages the sources of a read of one explicit page named (clauses
//! 5.5.9.1 and 6.3.10).
//!
//! Clause 5.5.9.1 gives a client a pointer to the following page for as long as
//! there is one, and may leave any entity count behind it: a page shorter than
//! was asked for, or an empty one, says nothing of the end. The pointer can be
//! "completely opaque" (clause 5.5.9.2), so the page it names is asked for as it
//! is named. A consumer that pages through the sources itself asks for these
//! instead of an offset, which a source that caps its pages lower than asked
//! would answer from past what it left out.

use crate::{read_fan_out::ForwardedRead, source_continuation::SourceContinuation};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::collections::HashMap;
use url::Url;

/// A page a source named after the one it answered.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NamedPage {
    /// The page at this URL.
    At(Url),
    /// A page whose pointer the broker doesn't follow. It still says that the
    /// answer goes on.
    Unfollowable,
}

/// The next pages the sources named, for each registration that named one a page
/// for every read of it that did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LinkedPages(HashMap<Identifier, Vec<NamedPage>>);

impl LinkedPages {
    /// Take in where the answer to one read of `registration` continues.
    pub(crate) fn note(&mut self, registration: &Identifier, continuation: SourceContinuation) {
        let named = match continuation {
            SourceContinuation::Complete => return,
            SourceContinuation::Next(url) => NamedPage::At(*url),
            SourceContinuation::Unfollowable(_) => NamedPage::Unfollowable,
        };
        // clone: the pages outlive the answer they were named in
        self.0.entry(registration.clone()).or_default().push(named);
    }

    /// Whether the source of `registration` named a page after the one it
    /// answered.
    #[must_use]
    pub fn follow(&self, registration: &Identifier) -> bool {
        self.0.contains_key(registration)
    }

    /// The reads that ask the source of `registration` for the pages it named;
    /// `None` where it named none, or one that is not followed.
    pub(crate) fn reads_of(&self, registration: &Identifier) -> Option<Vec<ForwardedRead>> {
        let named = self.0.get(registration)?;
        named
            .iter()
            .map(|page| match page {
                NamedPage::At(url) => Some(ForwardedRead::Get(Ok(url.clone()))), // clone: the read owns the URL it asks for
                NamedPage::Unfollowable => None,
            })
            .collect()
    }
}
