//! The terms of one processed context that decide how a document written
//! under it is read, held for as long as the context is.
//!
//! [`ContextReading`] borrows the aliases, the containers and the terms
//! expansion reads otherwise than as a term of a context for one reading. A
//! request context is admitted once and read from many places (the body, each
//! batch item, a Temporal Evolution), so the admission keeps them together as
//! [`ContextTerms`], the last also the terms the clause 4.6.4 key rule reads a
//! written value through, and lends a [`ContextReading`] to each reader.

use crate::{
    compact_node::context_reading::ContextReading,
    container_terms::ContainerTerms,
    core_term_aliases::CoreTermAliases,
    expansion_key_terms::ExpansionKeyTerms,
};
use std::sync::LazyLock;

/// The terms every context has: the clause 4.4 keyword spellings of `id` and
/// `type`, no container, and the Core `@context`'s terms that read otherwise
/// than as a term.
static KEYWORD_SPELLINGS: LazyLock<ContextTerms> = LazyLock::new(|| {
    ContextTerms::new(
        CoreTermAliases::keyword_spellings().clone(),
        ContainerTerms::none(),
        ExpansionKeyTerms::core().clone(),
    )
});

/// The terms a context defines for core terms, the terms whose container
/// reshapes what is written under them, and the terms that decide which keys
/// of a written value expansion keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextTerms {
    /// The terms the context defines for core terms.
    aliases: CoreTermAliases,
    /// The terms whose container reshapes what is written under them.
    containers: ContainerTerms,
    /// The terms that read otherwise than as a term when a value written
    /// under the context is expanded.
    keys: ExpansionKeyTerms,
}

impl ContextTerms {
    /// The terms every context has: the clause 4.4 keyword spellings of `id`
    /// and `type`, no container, and the Core `@context`'s terms that read
    /// otherwise than as a term.
    #[must_use]
    pub fn keyword_spellings() -> &'static ContextTerms {
        &KEYWORD_SPELLINGS
    }

    /// The terms `aliases`, `containers` and `keys` make up.
    #[must_use]
    pub const fn new(aliases: CoreTermAliases, containers: ContainerTerms, keys: ExpansionKeyTerms) -> ContextTerms {
        ContextTerms { aliases, containers, keys }
    }

    /// The terms the context defines for core terms.
    #[must_use]
    pub const fn aliases(&self) -> &CoreTermAliases {
        &self.aliases
    }

    /// The terms whose container reshapes what is written under them.
    #[must_use]
    pub const fn containers(&self) -> &ContainerTerms {
        &self.containers
    }

    /// The terms that read otherwise than as a term when a value written
    /// under the context is expanded.
    #[must_use]
    pub const fn key_terms(&self) -> &ExpansionKeyTerms {
        &self.keys
    }

    /// How a document written under the context is read.
    #[must_use]
    pub fn reading(&self) -> ContextReading<'_> {
        ContextReading::new(&self.aliases, &self.containers).with_key_terms(&self.keys)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        container_terms::{ContainerTerms, TermContainer},
        context_terms::ContextTerms,
        core_term_aliases::CoreTermAliases,
        expansion_key_terms::{ExpansionKeyTerms, TermReading},
    };
    use std::borrow::Cow;

    #[test]
    fn the_terms_of_a_context_are_the_aliases_containers_and_key_terms_it_was_built_from() {
        let mut aliases = CoreTermAliases::none();
        aliases.alias("kind", "type");
        let mut containers = ContainerTerms::none();
        containers.contain("kind", TermContainer::Set);
        let mut keys = ExpansionKeyTerms::none();
        keys.record("settings", TermReading::Literal);
        let terms = ContextTerms::new(aliases, containers, keys);
        pretty_assertions::assert_eq!(terms.aliases().core_name(Cow::Borrowed("kind")), "type");
        pretty_assertions::assert_eq!(terms.containers().container_of("kind"), Some(TermContainer::Set));
        pretty_assertions::assert_eq!(terms.key_terms().reading_of("settings"), Some(TermReading::Literal));
    }

    #[test]
    fn the_keyword_spellings_read_values_through_the_core_key_terms() {
        pretty_assertions::assert_eq!(ContextTerms::keyword_spellings().key_terms(), ExpansionKeyTerms::core());
    }
}
