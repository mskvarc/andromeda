//! What value compaction makes of the values written under one key, read off
//! the key's term definition once, when the key is selected.
//!
//! Value compaction (JSON-LD 1.1 API, Value Compaction) writes a value object
//! as its bare `@value` when the term it is written under already says what
//! the object spells out: a literal of the term's type mapping, or an untyped
//! literal under a term with no type mapping, a string only where no language
//! and no direction are in force. A node reference under an `@id`-typed term
//! is its `@id` compacted as an IRI with `vocab` false. Those answers depend on
//! the term's type, language and direction mappings and the context's default
//! language and base direction alone, so a key carries them and the walk
//! writes such a value itself. Under a term whose type mapping is `@json`, a
//! `@json` value object compacts to the JSON it holds, which the walk reads
//! from the literal's text. Every other value is left to the processor.

use crate::{compacted::Compacted, expanded_item::scalar_of, reserved_terms::reserved};
use jsonld::{BlankIdBuf, Context, IriBuf, Type, Value, object::Literal};

/// What the values written under one key compact to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValueRule {
    /// No type mapping, and neither a language nor a direction in force: an
    /// untyped literal compacts to its value.
    Bare,
    /// No type mapping, with a language or a direction in force: an untyped
    /// number, boolean or `null` compacts to its value.
    BareUnlessString,
    /// The type mapping is the NGSI-LD `DateTime` datatype (clause 4.6.3): a
    /// literal of that datatype compacts to its value.
    DateTime,
    /// The type mapping is `@id`: a node reference compacts to its `@id`'s
    /// IRI compaction.
    Identifier,
    /// The type mapping is `@json`: a `@json` value compacts to its JSON, and
    /// the processor compacts every other value.
    Json,
    /// Any other type mapping: the processor compacts every value.
    Processor,
}

impl ValueRule {
    /// The rule of the key `key` in `context`, which need not be a term.
    pub(crate) fn of(context: &Context<IriBuf, BlankIdBuf>, key: &str) -> ValueRule {
        let definition = context.get(key);
        let language = match definition.and_then(|definition| definition.language()) {
            Some(language) => language.option().is_some(),
            None => context.default_language().is_some(),
        };
        let direction = match definition.and_then(|definition| definition.direction()) {
            Some(direction) => direction.option().is_some(),
            None => context.default_base_direction().is_some(),
        };
        match definition.and_then(|definition| definition.typ()) {
            None if !language && !direction => ValueRule::Bare,
            None => ValueRule::BareUnlessString,
            Some(Type::Id) => ValueRule::Identifier,
            Some(Type::Iri(datatype)) if *datatype == reserved().date_time => ValueRule::DateTime,
            Some(Type::Json) => ValueRule::Json,
            Some(Type::Iri(_) | Type::None | Type::Vocab) => ValueRule::Processor,
        }
    }

    /// What `value` compacts to under a key of this rule when that is its
    /// bare `@value`, or `None` when the processor compacts it.
    pub(crate) fn bare<'a>(self, value: &Value<IriBuf>) -> Option<Compacted<'a>> {
        let Value::Literal(literal, datatype) = value else {
            return None;
        };
        let bare = match (datatype, self) {
            (None, ValueRule::Bare) => true,
            (None, ValueRule::BareUnlessString) => !matches!(literal, Literal::String(_)),
            (Some(datatype), ValueRule::DateTime) => *datatype == reserved().date_time,
            (None, ValueRule::DateTime | ValueRule::Identifier | ValueRule::Json | ValueRule::Processor)
            | (Some(_), ValueRule::Bare | ValueRule::BareUnlessString | ValueRule::Identifier | ValueRule::Json | ValueRule::Processor) => false,
        };
        bare.then(|| scalar_of(value))
    }
}
