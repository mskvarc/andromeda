//! How a compact node written under one context is read: without the
//! containers of the context's terms, each member under the core term its
//! name stands for.
//!
//! A document compacted under a context (a compacted response, a peer's
//! answer, a notification) writes a core term under the term the context
//! defines for it (clause 5.5.7, JSON-LD 1.1 API section 6.2.2) and a member
//! in the shape the container of its term gives (JSON-LD 1.1 section 4.6).
//! The containers are undone first, since a container belongs to the term as
//! written, and the aliases are read after; a context that gives no term a
//! container is read through its aliases alone. Every reader of a document
//! written under a context, a compact node read through its layers or a body
//! decoded straight into a resource, asks
//! [`ContextReading::undone_containers`] for that decision.
//!
//! A typed member whose objects hold core terms of their own (the entries of
//! an `objectList`, the members of a `GeoJSON` geometry) is decoded under the
//! same terms. Its reading starts from [`ContextReading::of_typed_member`] and
//! takes the aliases and containers of each layer the node is read through; a
//! typed member of a body decoded straight from its text takes those of the
//! body's reading at once. It undoes the container of a term only when the
//! term stands for a core term: inside a typed member only such a term writes
//! a member the decoding reads, and any other member (a geometry's foreign
//! member) is data, read as written whatever the container of its term. It
//! leaves the clause 4.4 keyword spellings `@id` and `@type` as written, for
//! the decoding of the typed member to read by the member's own rule: a
//! geometry reads `@type` as its `type` and `@id` as its member `id`, and an
//! `objectList` entry refuses `@id` as it refuses `id`. Under the Core
//! @context alone the reading applies no term, and the typed member is
//! decoded with no wrapper.

use crate::{
    aliased_deserializer::{Place, aliased_visitor::AliasedSeed},
    compact_node::{aliased_node::AliasedNode, contained_node::ContainedNode, context_node::ContextNode},
    container_terms::{ContainerTerms, TermContainer},
    context_terms::ContextTerms,
    core_term_aliases::{CoreTermAliases, Standing},
    expansion_key_terms::ExpansionKeyTerms,
    held_member::MemberHolding,
    redefining_term::RedefiningTerm,
};
use andromeda_json_literal::{admission::JsonLiteralError, piece::JsonPiece};
use std::{borrow::Cow, sync::LazyLock};

/// No alias: the aliases a typed member's reading starts from.
static NO_ALIASES: LazyLock<CoreTermAliases> = LazyLock::new(CoreTermAliases::none);

/// No container: the containers a typed member's reading starts from.
static NO_CONTAINERS: LazyLock<ContainerTerms> = LazyLock::new(ContainerTerms::none);

/// Whether a reading reads the clause 4.4 keyword spellings `@id` and `@type`
/// as `id` and `type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeywordSpellings {
    /// `@id` is read as `id` and `@type` as `type`.
    Read,
    /// `@id` and `@type` are left as written, for the decoding of a typed
    /// member to read by the member's own rule.
    AsWritten,
}

/// What a reading does with a member under a term redefining a core term that
/// it holds no reading of, beyond leaving it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnreadMembers {
    /// The member is noted in the holding, the first noted being the body's
    /// refusal.
    Noted,
    /// The member is left out alone: the reading retraces a decoding that
    /// already noted what it met.
    LeftOut,
}

/// The terms of one context a compact node written under it is read through.
#[derive(Debug, Clone, Copy)]
pub struct ContextReading<'c> {
    /// The terms the context defines for core terms.
    aliases: &'c CoreTermAliases,
    /// The terms whose container reshapes what is compacted under them.
    containers: &'c ContainerTerms,
    /// The terms JSON-LD expansion reads otherwise than as a term.
    keys: &'c ExpansionKeyTerms,
    /// Whether the keyword spellings are read as the core terms they spell.
    keywords: KeywordSpellings,
    /// Where a body decoded straight into a resource finds the readings of
    /// the members it meets under a term redefining a core term; `None` reads
    /// such a member under its core term as written.
    holding: Option<&'c MemberHolding>,
    /// What becomes of a member under such a term the holding has no reading
    /// of.
    unread: UnreadMembers,
}

impl<'c> ContextReading<'c> {
    /// Read through `aliases` and without `containers`, under a context whose
    /// terms that expansion reads otherwise than as a term are those of the
    /// Core `@context` alone.
    #[must_use]
    pub fn new(aliases: &'c CoreTermAliases, containers: &'c ContainerTerms) -> ContextReading<'c> {
        ContextReading {
            aliases,
            containers,
            keys: ExpansionKeyTerms::core(),
            keywords: KeywordSpellings::Read,
            holding: None,
            unread: UnreadMembers::Noted,
        }
    }

    /// The same reading, under a context whose terms that expansion reads
    /// otherwise than as a term are `keys`.
    #[must_use]
    pub const fn with_key_terms(self, keys: &'c ExpansionKeyTerms) -> ContextReading<'c> {
        ContextReading { keys, ..self }
    }

    /// The same reading, reading every member written under a term that
    /// redefines a core term as `holding` says, and noting there the first
    /// it has no reading of.
    #[must_use]
    pub const fn holding(self, holding: &'c MemberHolding) -> ContextReading<'c> {
        ContextReading {
            holding: Some(holding),
            ..self
        }
    }

    /// The same reading, noting no member it has no reading of: a decoding
    /// retracing one that failed meets the members in another order, and
    /// answers for none the failed decoding never reached.
    #[must_use]
    pub const fn retracing(self) -> ContextReading<'c> {
        ContextReading {
            unread: UnreadMembers::LeftOut,
            ..self
        }
    }

    /// Where the readings of members written under a term redefining a core
    /// term are found, when the reading has them and its aliases have such a
    /// term.
    #[must_use]
    pub const fn member_holding(self) -> Option<&'c MemberHolding> {
        match self.holding {
            Some(holding) if self.aliases.redefines_core_terms() => Some(holding),
            Some(_) | None => None,
        }
    }

    /// Leave out the member written under `term` holding `value`, which the
    /// holding has no reading of, noting it there unless the reading
    /// retraces a failed decoding.
    ///
    /// # Errors
    ///
    /// Returns the refusal of a value no JSON literal admits.
    pub(crate) fn leave_out(self, term: &RedefiningTerm, value: JsonPiece<'_>) -> Result<(), JsonLiteralError> {
        match (self.holding, self.unread) {
            (Some(holding), UnreadMembers::Noted) => holding.leave_out(term, value),
            (Some(_), UnreadMembers::LeftOut) | (None, UnreadMembers::Noted | UnreadMembers::LeftOut) => Ok(()),
        }
    }

    /// The same reading through `aliases`.
    #[must_use]
    pub const fn with_aliases(self, aliases: &'c CoreTermAliases) -> ContextReading<'c> {
        ContextReading { aliases, ..self }
    }

    /// The same reading without `containers`.
    #[must_use]
    pub const fn with_containers(self, containers: &'c ContainerTerms) -> ContextReading<'c> {
        ContextReading { containers, ..self }
    }

    /// Whether the reading leaves every name and string as written: no
    /// container to undo and no alias it reads.
    #[must_use]
    pub fn reads_as_written(self) -> bool {
        self.undone_containers().is_none()
            && match self.keywords {
                KeywordSpellings::Read => self.aliases.is_empty(),
                KeywordSpellings::AsWritten => self.aliases.defines_no_context_term(),
            }
    }

    /// The core member a member written `name` stands for.
    pub(crate) fn member_name(self, name: Cow<'_, str>) -> Cow<'_, str> {
        if self.keeps(&name) { name } else { self.aliases.core_name(name) }
    }

    /// The string `text`, standing where `standing` says, read through the
    /// aliases.
    pub(crate) fn string(self, text: Cow<'_, str>, standing: Standing) -> Cow<'_, str> {
        if self.keeps(&text) { text } else { self.aliases.string(text, standing) }
    }

    /// `seed`, handed the value of a typed member read through the reading.
    #[must_use]
    pub const fn typed_member_seed<S>(self, seed: S) -> AliasedSeed<'c, 'static, S> {
        AliasedSeed::new(seed, self, Place::Value(Standing::Node))
    }

    /// The reading a typed member of a document read through this reading is
    /// decoded through: the same aliases and containers, the keyword spellings
    /// left as written. It is the reading [`ContextReading::of_typed_member`]
    /// gathers through the layers of a compact node of that document.
    pub(crate) const fn for_typed_member(self) -> ContextReading<'c> {
        ContextReading {
            keywords: KeywordSpellings::AsWritten,
            ..self
        }
    }

    /// Whether `written` is a keyword spelling the reading keeps as written.
    fn keeps(self, written: &str) -> bool {
        self.keywords == KeywordSpellings::AsWritten && CoreTermAliases::is_keyword_spelling(written)
    }

    /// The terms the context defines for core terms.
    #[must_use]
    pub const fn aliases(self) -> &'c CoreTermAliases {
        self.aliases
    }

    /// The terms whose container reshapes what is written under them.
    #[must_use]
    pub const fn containers(self) -> &'c ContainerTerms {
        self.containers
    }

    /// The containers a reading undoes, or none when it undoes no container:
    /// the document is then read through the aliases alone, since undoing
    /// containers looks every member name up. A typed member's reading
    /// undoes a container only when a term for a core term has one.
    #[must_use]
    pub fn undone_containers(self) -> Option<&'c ContainerTerms> {
        let undoes = match self.keywords {
            KeywordSpellings::Read => !self.containers.is_empty(),
            KeywordSpellings::AsWritten => !self.containers.is_empty() && self.aliases.terms().any(|term| self.containers.container_of(term).is_some()),
        };
        undoes.then_some(self.containers)
    }

    /// The container undone for a member written `name`: that of its term, and
    /// in a typed member's reading only when the term stands for a core term.
    pub(crate) fn container_of(self, name: &str) -> Option<TermContainer> {
        match self.keywords {
            KeywordSpellings::Read => self.containers.container_of(name),
            KeywordSpellings::AsWritten => self.containers.container_of(name).filter(|_| self.aliases.stands_for_core_term(name)),
        }
    }

    /// `node`, read without the containers and through the aliases; through
    /// the aliases alone when no term has a container to undo.
    #[must_use]
    pub fn read<N>(self, node: N) -> ContextNode<'c, N> {
        match self.undone_containers() {
            None => ContextNode::Aliased(AliasedNode::new(node, self.aliases, self.keys)),
            Some(containers) => ContextNode::Contained(AliasedNode::new(ContainedNode::new(node, containers), self.aliases, self.keys)),
        }
    }
}

impl ContextReading<'static> {
    /// The reading a typed member's value starts from: no alias, no
    /// container, and the keyword spellings left as written for the member's
    /// own decoding to read. Each layer the node is read through adds its own
    /// terms.
    #[must_use]
    pub fn of_typed_member() -> ContextReading<'static> {
        ContextReading {
            aliases: &NO_ALIASES,
            containers: &NO_CONTAINERS,
            keys: ExpansionKeyTerms::core(),
            keywords: KeywordSpellings::AsWritten,
            holding: None,
            unread: UnreadMembers::Noted,
        }
    }

    /// The reading every context gives: the clause 4.4 keyword spellings of
    /// `id` and `type`, and no container.
    #[must_use]
    pub fn keyword_spellings() -> ContextReading<'static> {
        ContextTerms::keyword_spellings().reading()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        compact_node::{CompactNode, NodeShape, context_node::ContextNode, context_reading::ContextReading},
        container_terms::{ContainerTerms, TermContainer},
        core_term_aliases::CoreTermAliases,
    };
    use andromeda_json_literal::piece::JsonPiece;
    use serde_json::value::RawValue;

    /// A `@set` alias of `@type` is read as `type`, its array of one as the
    /// class it holds.
    #[test]
    fn a_set_alias_of_type_reads_as_one_core_type() {
        let mut aliases = CoreTermAliases::none();
        aliases.alias("kind", "type");
        let mut containers = ContainerTerms::none();
        containers.contain("kind", TermContainer::Set);
        let text = RawValue::from_string(r#"{"kind": ["Property"]}"#.to_owned()).expect("JSON");
        let node = ContextReading::new(&aliases, &containers).read(JsonPiece::new(&text));
        let kind = node.member("type").map(CompactNode::shape);
        assert!(matches!(&kind, Some(NodeShape::String(text)) if text == "Property"), "{kind:?}");
    }

    #[test]
    fn the_keyword_spellings_read_at_type_as_type() {
        let text = RawValue::from_string(r#"{"@type": "Property"}"#.to_owned()).expect("JSON");
        let node = ContextReading::keyword_spellings().read(JsonPiece::new(&text));
        assert!(node.member("type").is_some());
    }

    #[test]
    fn a_context_giving_no_term_a_container_reads_through_its_aliases_alone() {
        let text = RawValue::from_string(r#"{"kind": ["Property"]}"#.to_owned()).expect("JSON");
        let aliases = CoreTermAliases::keyword_spellings();
        let none = ContainerTerms::none();
        assert!(matches!(
            ContextReading::new(aliases, &none).read(JsonPiece::new(&text)),
            ContextNode::Aliased(_)
        ));
        let mut containers = ContainerTerms::none();
        containers.contain("kind", TermContainer::Set);
        assert!(matches!(
            ContextReading::new(aliases, &containers).read(JsonPiece::new(&text)),
            ContextNode::Contained(_)
        ));
    }
}
