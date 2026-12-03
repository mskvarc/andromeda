//! The one rule for reading a core NGSI-LD term written under another term.
//!
//! Clause 4.4 lets a document write `@id` and `@type` where `id` and `type`
//! stand. Clause 5.5.7 reads a request under its user `@context`, which may
//! define a term of its own for a core term: an alias of `@type`, a second
//! term for `ngsi-ld:hasValue`. Compaction selects such a term for a response
//! too (JSON-LD 1.1 API section 6.2.2, clause 4.5.0). The data is the same
//! whichever term spells it, so every reader of a compact document reads a
//! member written under an alias as the core term it stands for, and a `type`
//! value naming a core class through an alias as that class.
//!
//! A keyword spelling and every term a context aliases to it are one key
//! (JSON-LD 1.1 section 4.1.6): `@type`, `type` and an alias of `@type` name the
//! same member, read or refused alike wherever it stands.

use andromeda_ngsi_ld_vocabulary::keyword;
use foldhash::fast::RandomState;
use std::{borrow::Cow, collections::HashMap, sync::LazyLock};

/// The clause 4.4 keyword spellings of `id` and `type`, read under any
/// context.
static KEYWORD_SPELLINGS: LazyLock<CoreTermAliases> = LazyLock::new(|| {
    let mut aliases = CoreTermAliases::none();
    aliases.alias(keyword::ID, keyword::ID_ALIAS);
    aliases.alias(keyword::TYPE, keyword::TYPE_ALIAS);
    aliases
});

/// Where a value stands in a compact document, which decides whether its
/// strings are read through the aliases.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Standing {
    /// Any value: only the names of its members are read through the aliases.
    #[default]
    Node,
    /// The value of a `type` member: its strings name classes, read through
    /// the aliases too.
    Types,
}

impl Standing {
    /// Where the value of the member whose core name is `name` stands.
    #[must_use]
    pub fn of_member(name: &str) -> Standing {
        if name == keyword::TYPE_ALIAS { Standing::Types } else { Standing::Node }
    }
}

/// The terms a context defines for core NGSI-LD terms, each mapped to the
/// core term it stands for.
///
/// Every member name of a compact document is looked up here, and almost every
/// one misses. A name of a length no alias has is answered without hashing it;
/// any other is hashed with foldhash, the hasher the JSON-LD processor keys the
/// context's own term definitions with. foldhash is randomly seeded per process
/// and makes no promise of resisting an attacker who can observe timing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoreTermAliases {
    /// The core term each alias stands for, by the alias.
    terms: HashMap<Box<str>, &'static str, RandomState>,
    /// The lengths of the aliases.
    lengths: LengthSet,
}

/// A set of string lengths in bytes, every length from 63 up counted as one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct LengthSet(u64);

impl LengthSet {
    /// The set with the length of `text` added.
    const fn with(self, text: &str) -> LengthSet {
        LengthSet(self.0 | LengthSet::bit(text))
    }

    /// Whether the set may hold a string as long as `text`.
    const fn admits(self, text: &str) -> bool {
        self.0 & LengthSet::bit(text) != 0
    }

    /// The bit standing for the length of `text`.
    const fn bit(text: &str) -> u64 {
        let length = text.len();
        1 << if length < 63 { length } else { 63 }
    }
}

impl CoreTermAliases {
    /// No alias: every member is read under the name it is written with.
    #[must_use]
    pub fn none() -> CoreTermAliases {
        CoreTermAliases::default()
    }

    /// The aliases every context has: `@id` read as `id` and `@type` as
    /// `type` (clause 4.4).
    #[must_use]
    pub fn keyword_spellings() -> &'static CoreTermAliases {
        &KEYWORD_SPELLINGS
    }

    /// Read the term `alias` as the core term `core`.
    pub fn alias(&mut self, alias: &str, core: &'static str) {
        if alias != core {
            self.terms.insert(Box::from(alias), core);
            self.lengths = self.lengths.with(alias);
        }
    }

    /// Whether no term is read under another name.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Whether `name` is a clause 4.4 keyword spelling (`@id`, `@type`),
    /// which no context defines.
    #[must_use]
    pub fn is_keyword_spelling(name: &str) -> bool {
        KEYWORD_SPELLINGS.terms.contains_key(name)
    }

    /// The terms read under another name.
    pub fn terms(&self) -> impl Iterator<Item = &str> {
        self.terms.keys().map(AsRef::as_ref)
    }

    /// Whether the term `name` is read as a core term.
    #[must_use]
    pub fn stands_for_core_term(&self, name: &str) -> bool {
        self.lengths.admits(name) && self.terms.contains_key(name)
    }

    /// Whether every alias is a clause 4.4 keyword spelling: the context
    /// defines no term of its own for a core term.
    #[must_use]
    pub fn defines_no_context_term(&self) -> bool {
        self.terms.keys().all(|name| CoreTermAliases::is_keyword_spelling(name))
    }

    /// The core member a member written `name` stands for: `name` itself
    /// when the context defines it for no core term.
    #[must_use]
    pub fn core_name<'n>(&self, name: Cow<'n, str>) -> Cow<'n, str> {
        self.core_term(name)
    }

    /// The core class a `type` value written `value` names: `value` itself
    /// when the context defines it for no core term. A context term for
    /// `ngsi-ld:Property` names the `Property` class, as a member written
    /// under it names nothing a member could be.
    #[must_use]
    pub fn core_class<'n>(&self, value: Cow<'n, str>) -> Cow<'n, str> {
        self.core_term(value)
    }

    /// The string `text`, standing where `standing` says, read through the
    /// aliases: a class name of a `type` member is read as the core class it
    /// names, any other string as written.
    #[must_use]
    pub fn string<'n>(&self, text: Cow<'n, str>, standing: Standing) -> Cow<'n, str> {
        match standing {
            Standing::Types => self.core_class(text),
            Standing::Node => text,
        }
    }

    /// The core term `written` stands for, or `written` itself.
    fn core_term<'n>(&self, written: Cow<'n, str>) -> Cow<'n, str> {
        if !self.lengths.admits(&written) {
            return written;
        }
        match self.terms.get(written.as_ref()).copied() {
            Some(core) => Cow::Borrowed(core),
            None => written,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::core_term_aliases::{CoreTermAliases, Standing};
    use std::borrow::Cow;

    #[test]
    fn keyword_spellings_name_the_core_terms() {
        let aliases = CoreTermAliases::keyword_spellings();
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("@id")), "id");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("@type")), "type");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("@value")), "@value");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("speed")), "speed");
    }

    #[test]
    fn a_type_value_naming_a_core_class_alias_reads_as_the_class() {
        let mut aliases = CoreTermAliases::none();
        aliases.alias("Prop", "Property");
        pretty_assertions::assert_eq!(aliases.core_class(Cow::Borrowed("Prop")), "Property");
        pretty_assertions::assert_eq!(aliases.core_class(Cow::Borrowed("Vehicle")), "Vehicle");
    }

    #[test]
    fn only_a_string_of_a_type_member_is_read_as_a_class() {
        let mut aliases = CoreTermAliases::none();
        aliases.alias("Prop", "Property");
        pretty_assertions::assert_eq!(Standing::of_member("type"), Standing::Types);
        pretty_assertions::assert_eq!(Standing::of_member("value"), Standing::Node);
        pretty_assertions::assert_eq!(aliases.string(Cow::Borrowed("Prop"), Standing::Types), "Property");
        pretty_assertions::assert_eq!(aliases.string(Cow::Borrowed("Prop"), Standing::Node), "Prop");
    }

    #[test]
    fn a_name_is_read_through_an_alias_of_its_length_only() {
        let mut aliases = CoreTermAliases::none();
        let long = "https://example.org/a-term-written-longer-than-sixty-three-bytes/value";
        aliases.alias("v", "value");
        aliases.alias(long, "value");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("v")), "value");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("w")), "w");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("vv")), "vv");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed(long)), "value");
        let other = "https://example.org/another-term-written-longer-than-sixty-three-bytes/x";
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed(other)), other);
    }

    #[test]
    fn a_term_aliasing_itself_is_no_alias() {
        let mut aliases = CoreTermAliases::none();
        aliases.alias("value", "value");
        assert!(aliases.is_empty());
    }
}
