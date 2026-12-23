//! The vocabulary terms a grouping keys by their name.
//!
//! The groups of one aggregate are the members of a JSON object, so values
//! reading as one text are one group (RFC 8259 section 4). A vocabulary term is
//! recorded by its IRI and read under the name the request `@context` gives it,
//! which no store knows. One whose name is also the text of another value is
//! therefore handed to the store with that name, and grouped by it.

use andromeda_ngsi_ld_lexicon::reference::NgsiLdReference;
use std::vec;

/// A vocabulary term and the name the request `@context` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermName {
    /// The term, by its expanded name.
    pub term: NgsiLdReference,
    /// The text every read of the term answers it as.
    pub name: String,
}

/// The vocabulary terms grouped by their name and not by their IRI, none until
/// a read finds one that reads as another value does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TermNames(Vec<TermName>);

impl TermNames {
    /// Whether every term is grouped by its IRI.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The terms, each with its name.
    pub fn iter(&self) -> impl Iterator<Item = &TermName> {
        self.0.iter()
    }
}

impl FromIterator<TermName> for TermNames {
    fn from_iter<I: IntoIterator<Item = TermName>>(names: I) -> TermNames {
        TermNames(names.into_iter().collect())
    }
}

impl Extend<TermName> for TermNames {
    /// Add each of `names` whose term has none yet.
    fn extend<I: IntoIterator<Item = TermName>>(&mut self, names: I) {
        for name in names {
            if !self.0.iter().any(|known| known.term == name.term) {
                self.0.push(name);
            }
        }
    }
}

impl IntoIterator for TermNames {
    type IntoIter = vec::IntoIter<TermName>;
    type Item = TermName;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::grouping::term_names::{TermName, TermNames};
    use pretty_assertions::assert_eq;

    fn named(iri: &str, name: &str) -> TermName {
        TermName {
            term: iri.parse().expect("a name"),
            name: name.to_owned(),
        }
    }

    /// Several Entities of one read may name the same term.
    #[test]
    fn a_term_is_held_once() {
        let mut names = TermNames::default();
        assert!(names.is_empty());
        let (north, south) = (named("https://example.com/north", "north"), named("https://example.com/south", "south"));
        names.extend([north.clone(), south.clone()]);
        names.extend([north.clone()]);
        assert_eq!(names.into_iter().collect::<Vec<_>>(), [north, south]);
    }
}
