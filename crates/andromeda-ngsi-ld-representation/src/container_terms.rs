//! The terms of a context whose container reshapes the members compacted
//! under them, and how such a member is read back.
//!
//! JSON-LD 1.1 compaction writes a value under a term whose definition names a
//! container in the shape that container gives (JSON-LD 1.1 section 4.6): an
//! array of one for a `@set`, an object keyed by index, identifier or type for
//! a map container, and the members of a `@nest` alias moved into an object of
//! their own. A user `@context` may define any of them (clause 5.5.7), and the
//! data is the same whichever shape compaction gave it, so the compact model
//! reads a member written under such a term as compaction writes it without
//! the container. The containers the Core `@context` gives its own terms (the
//! `@language` map of `languageMap`) are the NGSI-LD shape itself and are not
//! among these terms. Nor is a term whose type mapping is `@json`: JSON-LD 1.1
//! expansion reads the whole value under it as one JSON literal (JSON-LD 1.1
//! API, Expansion Algorithm step 13.6), so its container reshapes nothing and
//! an array under it is read as written.

use foldhash::fast::RandomState;
use std::collections::HashMap;

/// What a term's container makes of the members compacted under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TermContainer {
    /// `@set`: a single value is written as an array of one.
    Set,
    /// `@index`, `@id`, `@type` or `@graph`: the values are written as the
    /// values of an object keyed by what the container names.
    Map,
    /// An alias of `@nest`: the members nested under it belong to the object
    /// it is a member of.
    Nest,
}

/// The terms of a context whose container reshapes what is compacted under
/// them.
///
/// Every member name of a compact document is looked up here, so the terms are
/// hashed with foldhash, a fast hasher randomly seeded per process, the one the
/// JSON-LD processor keys the context's own term definitions with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContainerTerms {
    /// The container of each term that has one, by the term.
    terms: HashMap<Box<str>, TermContainer, RandomState>,
    /// Whether a term is an alias of `@nest`, kept as the terms are recorded
    /// so that a reading asks it without visiting every term.
    nests: bool,
}

impl ContainerTerms {
    /// No term reshapes what is compacted under it.
    #[must_use]
    pub fn none() -> ContainerTerms {
        ContainerTerms::default()
    }

    /// Record that `container` reshapes what is compacted under `term`.
    pub fn contain(&mut self, term: &str, container: TermContainer) {
        self.terms.insert(Box::from(term), container);
        self.nests = self.terms.values().any(|container| *container == TermContainer::Nest);
    }

    /// Whether no term reshapes what is compacted under it.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// The container of the term `name`, when it reshapes what is compacted
    /// under it.
    #[must_use]
    pub fn container_of(&self, name: &str) -> Option<TermContainer> {
        self.terms.get(name).copied()
    }

    /// Whether a term is an alias of `@nest`, so that one member written
    /// under it may stand for any number of members of the object holding it.
    #[must_use]
    pub const fn nests(&self) -> bool {
        self.nests
    }
}

#[cfg(test)]
mod tests {
    use crate::container_terms::{ContainerTerms, TermContainer};

    #[test]
    fn a_term_is_read_by_the_container_recorded_for_it() {
        let mut terms = ContainerTerms::none();
        assert!(terms.is_empty());
        terms.contain("tps", TermContainer::Set);
        terms.contain("n", TermContainer::Nest);
        pretty_assertions::assert_eq!(terms.container_of("tps"), Some(TermContainer::Set));
        pretty_assertions::assert_eq!(terms.container_of("n"), Some(TermContainer::Nest));
        pretty_assertions::assert_eq!(terms.container_of("speed"), None);
    }

    #[test]
    fn only_a_nest_alias_makes_the_terms_nest() {
        let mut terms = ContainerTerms::none();
        terms.contain("tps", TermContainer::Set);
        terms.contain("speed", TermContainer::Map);
        assert!(!terms.nests());
        terms.contain("n", TermContainer::Nest);
        assert!(terms.nests());
        terms.contain("n", TermContainer::Set);
        assert!(!terms.nests());
    }
}
