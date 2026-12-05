//! The terms of a context that decide which keys of a compact value JSON-LD
//! expansion keeps.
//!
//! JSON-LD 1.1 expansion reads a key by what it stands for: a keyword, spelled
//! as one or written under a term the context aliases to it (JSON-LD 1.1
//! section 4.1.6), or a term. Under a term whose container is `@language` the
//! keys are language tags; under one whose container is `@index`, `@id` or
//! `@type` they are indexes, identifiers or types, `@none` among them (section
//! 9.16); and the value of a term whose type mapping is `@json` is one JSON
//! literal, never expanded, whatever the term's container (JSON-LD 1.1 API,
//! Expansion Algorithm step 13.6). A term the context maps to null expands to
//! nothing, so expansion drops a key written with it and the value under it
//! (step 13.3). Every other term is read as a term. The terms that read
//! otherwise are a property of the processed context alone:
//! the Core `@context` defines its own ([`ExpansionKeyTerms::core`]), which a
//! user `@context` cannot redefine, being protected, and adds its own.

use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use foldhash::fast::RandomState;
use jsonld_syntax::Keyword;
use std::{collections::HashMap, sync::LazyLock};

/// The terms the Core `@context` defines that read otherwise than as a term.
static CORE: LazyLock<ExpansionKeyTerms> = LazyLock::new(|| {
    let mut terms = ExpansionKeyTerms::none();
    terms.record(keyword::ID_ALIAS, TermReading::Keyword(Keyword::Id));
    terms.record(keyword::TYPE_ALIAS, TermReading::Keyword(Keyword::Type));
    for literal in [
        compact_properties::CONTEXT_SOURCE_EXTRAS,
        compact_properties::JSON,
        compact_properties::PREVIOUS_JSON,
        compact_properties::PROBLEM_DETAILS,
    ] {
        terms.record(literal, TermReading::Literal);
    }
    for language_map in [compact_properties::LANGUAGE_MAP, compact_properties::PREVIOUS_LANGUAGE_MAP] {
        terms.record(language_map, TermReading::LanguageMap);
    }
    for keyed_map in [compact_properties::DATASET, compact_properties::ENTITY_MAP] {
        terms.record(keyed_map, TermReading::KeyedMap);
    }
    terms
});

/// What a term makes of the key written with it and of the value under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermReading {
    /// The term is an alias of the keyword: the key stands for it.
    Keyword(Keyword),
    /// The term's container is `@language`: the value is a language map,
    /// keyed by language tags.
    LanguageMap,
    /// The term's container is `@index`, `@id` or `@type`, alone or beside
    /// `@graph`: the value is a map keyed by what the container names, each
    /// of its values a node.
    KeyedMap,
    /// The term's type mapping is `@json`: the value is one JSON literal.
    Literal,
    /// The term's IRI mapping is null (JSON-LD 1.1 API, Create Term
    /// Definition step 14.1): the key expands to nothing, and expansion drops
    /// it with the value under it.
    NullMapped,
}

/// The terms of one context that read otherwise than as a term.
///
/// Every key of a written value is looked up here, so the terms are hashed
/// with foldhash, a fast hasher randomly seeded per process, the one the JSON-LD
/// processor keys the context's own term definitions with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExpansionKeyTerms(HashMap<Box<str>, TermReading, RandomState>);

impl ExpansionKeyTerms {
    /// No term reads otherwise than as a term.
    #[must_use]
    pub fn none() -> ExpansionKeyTerms {
        ExpansionKeyTerms::default()
    }

    /// The terms of the Core `@context` that read otherwise than as a term:
    /// its aliases of `@id` and `@type`, its four terms typed `@json`, its two
    /// `@language` maps and its two `@index` maps.
    #[must_use]
    pub fn core() -> &'static ExpansionKeyTerms {
        &CORE
    }

    /// Record that the term `term` reads as `reading`.
    pub fn record(&mut self, term: &str, reading: TermReading) {
        self.0.insert(Box::from(term), reading);
    }

    /// How a key written `name` reads, when otherwise than as a term: as the
    /// keyword it is spelled as, or as the term `name` reads.
    #[must_use]
    pub fn reading_of(&self, name: &str) -> Option<TermReading> {
        Keyword::try_from(name).ok().map(TermReading::Keyword).or_else(|| self.0.get(name).copied())
    }

    /// The keyword a key written `name` stands for: the keyword it is spelled
    /// as, or the one the term `name` aliases.
    #[must_use]
    pub fn keyword_of(&self, name: &str) -> Option<Keyword> {
        match self.reading_of(name) {
            Some(TermReading::Keyword(keyword)) => Some(keyword),
            Some(TermReading::LanguageMap | TermReading::KeyedMap | TermReading::Literal | TermReading::NullMapped) | None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::expansion_key_terms::{ExpansionKeyTerms, TermReading};
    use jsonld_syntax::Keyword;

    #[test]
    fn a_term_is_read_as_recorded() {
        let mut terms = ExpansionKeyTerms::none();
        terms.record("nada", TermReading::Keyword(Keyword::None));
        terms.record("settings", TermReading::Literal);
        terms.record("dropped", TermReading::NullMapped);
        pretty_assertions::assert_eq!(terms.reading_of("nada"), Some(TermReading::Keyword(Keyword::None)));
        pretty_assertions::assert_eq!(terms.reading_of("settings"), Some(TermReading::Literal));
        pretty_assertions::assert_eq!(terms.reading_of("dropped"), Some(TermReading::NullMapped));
        pretty_assertions::assert_eq!(terms.reading_of("speed"), None);
        pretty_assertions::assert_eq!(terms.reading_of("@set"), Some(TermReading::Keyword(Keyword::Set)));
        pretty_assertions::assert_eq!(terms.keyword_of("nada"), Some(Keyword::None));
        pretty_assertions::assert_eq!(terms.keyword_of("@vocab"), Some(Keyword::Vocab));
        pretty_assertions::assert_eq!(terms.keyword_of("settings"), None);
        pretty_assertions::assert_eq!(terms.keyword_of("dropped"), None);
        pretty_assertions::assert_eq!(terms.keyword_of("@foo"), None);
    }

    #[test]
    fn the_core_terms_read_as_the_core_context_defines_them() {
        let core = ExpansionKeyTerms::core();
        for (term, reading) in [
            ("id", TermReading::Keyword(Keyword::Id)),
            ("type", TermReading::Keyword(Keyword::Type)),
            ("json", TermReading::Literal),
            ("previousJson", TermReading::Literal),
            ("contextSourceExtras", TermReading::Literal),
            ("problemDetails", TermReading::Literal),
            ("languageMap", TermReading::LanguageMap),
            ("previousLanguageMap", TermReading::LanguageMap),
            ("dataset", TermReading::KeyedMap),
            ("entityMap", TermReading::KeyedMap),
        ] {
            pretty_assertions::assert_eq!(core.reading_of(term), Some(reading), "{term}");
        }
        for term in ["languageMaps", "value", "valueList", "object"] {
            pretty_assertions::assert_eq!(core.reading_of(term), None, "{term}");
        }
    }
}
