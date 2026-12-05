//! A term a context defines for a core term whose definition changes how a
//! value written under it expands.
//!
//! Clause 5.5.7 has every term of a request mean what the request's `@context`
//! expands it to, and JSON-LD 1.1 expansion reads a value under the
//! definition of the term it is written with (JSON-LD 1.1 API, Value
//! Expansion, and the Expansion Algorithm from step 13 on). A term for a core
//! term's IRI whose type mapping, language, direction, container, index
//! mapping, scoped context or reverse flag differs from the core term's
//! therefore gives a value under it another meaning than the core member's.
//! A reader takes the member's place in the document from the core term and
//! leaves its value to the JSON-LD processor, under the term it was written
//! with.

use crate::container_terms::TermContainer;
use std::sync::Arc;

/// A term as the context that defines it spells it: the key a member is
/// written under and the JSON-LD processor reads it under (JSON-LD 1.1
/// section 4.1). Every member held under one term shares its text.
#[derive(Debug, Clone, PartialEq, Eq, Hash, derive_more::Display)]
pub struct DefinedTerm(Arc<str>);

impl DefinedTerm {
    /// The term spelled `text`.
    #[must_use]
    pub fn new(text: &str) -> DefinedTerm {
        DefinedTerm(Arc::from(text))
    }

    /// The term's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A term a context defines for a core term, whose definition changes how a
/// value written under it expands. It is shown as the core member written
/// under the term.
#[derive(Debug, Clone, PartialEq, Eq, Hash, derive_more::Display)]
#[display("'{core}' written under the term '{term}'")]
pub struct RedefiningTerm {
    /// The term as the context defines it.
    term: DefinedTerm,
    /// The core term whose IRI the term expands to.
    core: &'static str,
    /// The container the term's definition names, as a reader undoes it for
    /// a term that defines a core term faithfully; `None` when it names none
    /// that reshapes a compacted value.
    container: Option<TermContainer>,
}

impl RedefiningTerm {
    /// The term `term`, defined for the core term `core` with no container
    /// that reshapes a compacted value.
    #[must_use]
    pub fn new(term: &str, core: &'static str) -> RedefiningTerm {
        RedefiningTerm {
            term: DefinedTerm::new(term),
            core,
            container: None,
        }
    }

    /// The same term, its definition naming `container`.
    #[must_use]
    pub fn within(self, container: TermContainer) -> RedefiningTerm {
        RedefiningTerm {
            container: Some(container),
            ..self
        }
    }

    /// The term as the context defines it.
    #[must_use]
    pub const fn term(&self) -> &DefinedTerm {
        &self.term
    }

    /// The core term whose IRI the term expands to.
    #[must_use]
    pub const fn core(&self) -> &'static str {
        self.core
    }

    /// The container the term's definition names, as a reader undoes it for
    /// a term that defines a core term faithfully.
    #[must_use]
    pub const fn container(&self) -> Option<TermContainer> {
        self.container
    }
}

#[cfg(test)]
mod tests {
    use crate::{container_terms::TermContainer, redefining_term::RedefiningTerm};

    #[test]
    fn a_redefining_term_names_the_term_and_the_core_term_it_stands_for() {
        let term = RedefiningTerm::new("v", "value").within(TermContainer::Set);
        pretty_assertions::assert_eq!((term.term().as_str(), term.core(), term.container()), ("v", "value", Some(TermContainer::Set)));
        pretty_assertions::assert_eq!(term.to_string(), "'value' written under the term 'v'");
    }
}
