//! Refusing the keys and the nulls a compact NGSI-LD document cannot be
//! written with: what JSON-LD expansion would drop or rewrite past recovery.
//!
//! A `@context` below the top level of a document is the other key clause
//! 5.5.7 refuses; it is a property of the request's user `@context`, found on
//! the request text by `crate::embedded_context_admission` and refused by the
//! user `@context` admission before any payload rule here is reached.
//!
//! Clause 4.6.4 requires a broker to "preserve the representation of the
//! content of the values provided by the context information providers and
//! return the original content". What JSON-LD 1.1 expansion drops or rewrites,
//! whatever the request's contexts say, cannot be, so it is refused rather
//! than silently changed:
//!
//! - a key that has the form of a JSON-LD keyword (`@` followed by letters)
//!   without being one, which expansion ignores, so the member and everything
//!   under it would vanish;
//! - in a node object, a key standing for a keyword expansion keeps nowhere
//!   in a node (JSON-LD 1.1 section 9.2, and the JSON-LD 1.1 API Expansion
//!   Algorithm step 13.4, which gives none of them an expanded value):
//!   `@base`, `@container`, `@direction`, `@import`, `@json`, `@language`,
//!   `@none`, `@prefix`, `@propagate`, `@protected`, `@version` and `@vocab`,
//!   spelled so or written under a term the context aliases to one (section
//!   4.1.6);
//! - in any object, a key written with a term the context maps to null, which
//!   expands to nothing, so expansion drops it with the value under it
//!   (Expansion Algorithm step 13.3);
//! - `@index` beside `@set`, which expansion drops with the set object it
//!   reads as its values (section 9.7, Expansion Algorithm step 17.2);
//! - in a value object, a key standing for `@language` whose value is the
//!   string `"@none"`: Expansion Algorithm step 13.4.8 keeps it as the
//!   language, but it names no language outside a language map and is no
//!   language tag (IETF RFC 5646), the only language the broker holds a
//!   value with, so the value could not be returned as written;
//! - an entry of a language, index, identifier or type map that holds no
//!   value, only empty arrays or sets, which expansion drops with its key, as
//!   it keeps a key only for the items of its value (Expansion Algorithm steps
//!   13.7.4.2 and 13.8.3.7);
//! - an empty key, or an empty `type`, inside an attribute: JSON-LD 1.1 forbids
//!   defining the empty string as a term, so IRI expansion turns it into the
//!   `@vocab` IRI itself, and IRI compaction returns a vocabulary-relative
//!   suffix only when it is not empty (JSON-LD 1.1 API, IRI compaction step
//!   4.1), so it would come back as `ngsi-ld:default-context/`;
//! - a JSON `null`, which expansion removes with the entry or the array item
//!   holding it: clauses 4.5.0 and 5.2.1 have no member admit it, and give a
//!   null value the JSON literal `{"@type": "@json", "@value": null}` and a
//!   removal the NGSI-LD Null.
//!
//! A member name is held to the same rules by [`screen_member_name`]: a name
//! the context aliases to a dropped keyword or maps to null, and, at the top
//! level of a document, one aliased to `@list`, which expansion drops there
//! (Expansion Algorithm step 13.4.11.1). The top level of a document and the names of its
//! attributes are held to the attribute-name rules by the decode of the
//! request, so the rules here read the values standing below them:
//! [`screen_keys_in_nested_value`] reads one such value, located from itself.
//!
//! The rules are decidable on the compact payload a client wrote and the terms
//! of its context ([`ExpansionKeyTerms`]), on nothing else. The walk reads
//! every object below a top-level member that the processor expands, a
//! Property's `value`, a geometry's foreign members and the values of a
//! language map among them. It reads no further where the processor keeps the
//! content as written: the value of a term whose type mapping is `@json` (the
//! core `json` among them), the `@value` of a value object, and a `@context`,
//! which the clause 5.5.7 rule reads. The keys of a language map are language
//! tags, and those of an index, identifier or type map are what the container
//! names, so neither is a term and `@none` is admitted among them.
//!
//! This is a statement about a representation, which is why it is stated here
//! rather than beside one write path. Which of the write paths run it is
//! decided by those paths: a payload a Context Source or another broker sent
//! back is not a user `@context` and is never screened.

use crate::{
    compact_key_admission::{
        compact_key_error::CompactKeyError,
        object_reading::{NodeKey, ObjectKind, ObjectReading, node_key},
        trail::Trail,
    },
    compact_node::{CompactNode, NodeMembers, NodeShape},
    expansion_key_terms::{ExpansionKeyTerms, TermReading},
};
use jsonld_syntax::{Keyword, is_keyword, is_keyword_like};

/// Where a member name stands in a document.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NameStanding {
    /// At the top level of the document: the name of an entity's attribute.
    DocumentTop,
    /// In a node below the top level: the name of a sub-attribute, of an
    /// attribute of an inline entity, or of a foreign member of a geometry.
    Attribute,
}

/// Refuse the first key or null the rules do not admit in a value standing
/// below the top level of a document, read as JSON-LD: the value of a typed
/// attribute instance, read apart from the document it was written in, its
/// keys read through `terms`.
///
/// # Errors
///
/// Returns the [`CompactKeyError`] of the first key or null refused, located
/// from the value itself.
pub fn screen_keys_in_nested_value<'n, N: CompactNode<'n>>(value: N, terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    screen_slot(value, Slot::Node, terms, &Trail::Top)
}

/// Refuse the first key or null the rules do not admit in the value of a
/// member written under `name`, read as the term `name` reads it: not at all
/// under a term typed `@json`, as a map under one whose container keys it.
///
/// # Errors
///
/// As [`screen_keys_in_nested_value`].
pub fn screen_keys_under_term<'n, N: CompactNode<'n>>(name: &str, value: N, terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    slot_for(terms.reading_of(name)).map_or(Ok(()), |slot| screen_slot(value, slot, terms, &Trail::Top))
}

/// Refuse a member name, standing where `standing` says, that expansion would
/// drop: a name of keyword form, an empty name, a name the context aliases to
/// a keyword a node object drops or maps to null, and at the top level of a
/// document a name aliased to `@list`.
///
/// # Errors
///
/// Returns the [`CompactKeyError`] of the name, located as `/` and the name.
pub fn screen_member_name(name: &str, standing: NameStanding, terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    screen_written_key(name, &Trail::Top)?;
    match (terms.reading_of(name), standing) {
        (Some(TermReading::Keyword(Keyword::List)), NameStanding::DocumentTop) => Err(CompactKeyError::DroppedTopLevelList {
            path: Trail::Top.pointer_to(name),
        }),
        (Some(TermReading::Keyword(keyword)), NameStanding::DocumentTop | NameStanding::Attribute) => refuse_dropped(keyword, name, &Trail::Top),
        (Some(TermReading::NullMapped), NameStanding::DocumentTop | NameStanding::Attribute) => Err(CompactKeyError::NullMappedTerm {
            path: Trail::Top.pointer_to(name),
        }),
        (Some(TermReading::LanguageMap | TermReading::KeyedMap | TermReading::Literal) | None, NameStanding::DocumentTop | NameStanding::Attribute) => Ok(()),
    }
}

/// How the value under one member is read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Slot {
    /// As JSON-LD: a value, list, set or node object, or an array of them.
    Node,
    /// As a language map: its keys are language tags, its values read as
    /// JSON-LD.
    LanguageMap,
    /// As an index, identifier or type map: its keys are what the container
    /// names, its values read as JSON-LD.
    KeyedMap,
}

/// The refusal of the key `name` of the object at `trail`, standing for
/// `keyword` in a node object, when expansion drops it there.
fn refuse_dropped(keyword: Keyword, name: &str, trail: &Trail<'_>) -> Result<(), CompactKeyError> {
    match node_key(keyword) {
        NodeKey::Dropped => Err(CompactKeyError::DroppedKeyword {
            path: trail.pointer_to(name),
            keyword,
        }),
        NodeKey::Kept | NodeKey::Classifies | NodeKey::Context => Ok(()),
    }
}

/// How the value of a member whose key reads as `key` is read; none where the
/// processor keeps it as written, or drops it with a key whose term maps to
/// null, which the key rule refuses.
const fn slot_for(key: Option<TermReading>) -> Option<Slot> {
    match key {
        Some(TermReading::Keyword(Keyword::Context | Keyword::Value) | TermReading::Literal | TermReading::NullMapped) => None,
        Some(TermReading::Keyword(_)) | None => Some(Slot::Node),
        Some(TermReading::LanguageMap) => Some(Slot::LanguageMap),
        Some(TermReading::KeyedMap) => Some(Slot::KeyedMap),
    }
}

/// Walk one value below the top level, standing at `trail`.
fn screen_slot<'n, N: CompactNode<'n>>(value: N, slot: Slot, terms: &ExpansionKeyTerms, trail: &Trail<'_>) -> Result<(), CompactKeyError> {
    screen_shape(value.shape(), slot, terms, trail)
}

/// Walk one value below the top level, standing at `trail`, as its shape
/// holds it: an object read as `slot` says, or every element of an array,
/// each read as JSON-LD.
fn screen_shape<'n, N: CompactNode<'n>>(
    shape: NodeShape<'n, Vec<N>, NodeMembers<'n, N>>,
    slot: Slot,
    terms: &ExpansionKeyTerms,
    trail: &Trail<'_>,
) -> Result<(), CompactKeyError> {
    match shape {
        NodeShape::Null => Err(CompactKeyError::NullValue { path: trail.pointer() }),
        NodeShape::Array(items) => items
            .into_iter()
            .enumerate()
            .try_for_each(|(index, item)| screen_slot(item, Slot::Node, terms, &trail.index(index))),
        NodeShape::Object(members) => match slot {
            Slot::Node => screen_object(&members, terms, trail),
            Slot::LanguageMap => screen_map_values(&members, terms, trail),
            Slot::KeyedMap => {
                members.iter().try_for_each(|(name, _)| screen_written_key(name, trail))?;
                screen_map_values(&members, terms, trail)
            }
        },
        NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Geometry(_) => Ok(()),
    }
}

/// Walk the values of a map whose keys are no terms, each read as JSON-LD,
/// refusing an entry that holds no value.
fn screen_map_values<'n, N: CompactNode<'n>>(members: &NodeMembers<'n, N>, terms: &ExpansionKeyTerms, trail: &Trail<'_>) -> Result<(), CompactKeyError> {
    members.iter().try_for_each(|(name, value)| {
        let entry = trail.member(name);
        let shape = value.shape();
        if expands_to_nothing(&shape, terms) {
            Err(CompactKeyError::EmptyMapEntry { path: entry.pointer() })
        } else {
            screen_shape(shape, Slot::Node, terms, &entry)
        }
    })
}

/// Whether the value `shape` holds expands to no item: an empty array, an
/// array whose elements each expand to none, or a set object whose `@set`
/// expands to none (JSON-LD 1.1 API, Expansion Algorithm steps 5.2 and 17.2).
/// A JSON `null` is left to the null rule.
fn expands_to_nothing<'n, N: CompactNode<'n>>(shape: &NodeShape<'n, Vec<N>, NodeMembers<'n, N>>, terms: &ExpansionKeyTerms) -> bool {
    match shape {
        NodeShape::Array(items) => items.iter().all(|item| expands_to_nothing(&item.shape(), terms)),
        NodeShape::Object(members) => {
            let reading = ObjectReading::of(members, terms);
            reading.kind() == ObjectKind::Set
                && members
                    .iter()
                    .zip(reading.keys())
                    .filter(|(_, key)| **key == Some(TermReading::Keyword(Keyword::Set)))
                    .all(|((_, set), _)| expands_to_nothing(&set.shape(), terms))
        }
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Geometry(_) => false,
    }
}

/// Refuse an object read as JSON-LD, standing at `trail`, that carries a key
/// the rules refuse, and descend into everything it holds the processor
/// expands. Each key is read once.
fn screen_object<'n, N: CompactNode<'n>>(members: &NodeMembers<'n, N>, terms: &ExpansionKeyTerms, trail: &Trail<'_>) -> Result<(), CompactKeyError> {
    let reading = ObjectReading::of(members, terms);
    let kind = reading.kind();
    members
        .iter()
        .zip(reading.keys())
        .try_for_each(|((name, value), key)| screen_key(name, value, *key, kind, trail))?;
    let literal = kind == ObjectKind::Value && is_json_literal(members, reading.keys(), terms);
    members.iter().zip(reading.keys()).try_for_each(|((name, value), key)| {
        let member = trail.member(name);
        match key {
            Some(TermReading::Keyword(Keyword::Value)) if literal => Ok(()),
            Some(TermReading::Keyword(Keyword::Value)) if value.is_null() => Err(CompactKeyError::NullValue { path: member.pointer() }),
            Some(TermReading::Keyword(_) | TermReading::LanguageMap | TermReading::KeyedMap | TermReading::Literal | TermReading::NullMapped) | None => {
                slot_for(*key).map_or(Ok(()), |slot| screen_slot(value, slot, terms, &member))
            }
        }
    })
}

/// Whether a value object holding `members`, whose keys read as `keys`, is a
/// JSON literal, its `@type` standing for `@json` (JSON-LD 1.1 API, Expansion
/// Algorithm step 13.4.7.1).
fn is_json_literal<'n, N: CompactNode<'n>>(members: &NodeMembers<'n, N>, keys: &[Option<TermReading>], terms: &ExpansionKeyTerms) -> bool {
    members.iter().zip(keys).any(|((_, value), key)| {
        *key == Some(TermReading::Keyword(Keyword::Type)) && value.text().is_some_and(|typ| terms.keyword_of(&typ) == Some(Keyword::Json))
    })
}

/// Refuse the key `name` of an object read as `kind`, standing at `trail`,
/// whose key reads as `key`, when expansion would drop it or rewrite it past
/// recovery.
fn screen_key<'n, N: CompactNode<'n>>(name: &str, value: N, key: Option<TermReading>, kind: ObjectKind, trail: &Trail<'_>) -> Result<(), CompactKeyError> {
    screen_written_key(name, trail)?;
    let keyword = match key {
        Some(TermReading::Keyword(keyword)) => Some(keyword),
        Some(TermReading::NullMapped) => return Err(CompactKeyError::NullMappedTerm { path: trail.pointer_to(name) }),
        Some(TermReading::LanguageMap | TermReading::KeyedMap | TermReading::Literal) | None => None,
    };
    if keyword == Some(Keyword::Type) && names_an_empty_type(value) {
        return Err(CompactKeyError::EmptyType { path: trail.pointer_to(name) });
    }
    if kind == ObjectKind::Value && keyword == Some(Keyword::Language) && names_the_none_language(value) {
        return Err(CompactKeyError::NoneLanguage { path: trail.pointer_to(name) });
    }
    match (kind, keyword) {
        (ObjectKind::Node, Some(keyword)) => refuse_dropped(keyword, name, trail),
        (ObjectKind::Set, Some(Keyword::Index)) => Err(CompactKeyError::DroppedSetIndex { path: trail.pointer_to(name) }),
        (ObjectKind::Value | ObjectKind::List | ObjectKind::Set, Some(_))
        | (ObjectKind::Value | ObjectKind::List | ObjectKind::Set | ObjectKind::Node, None) => Ok(()),
    }
}

/// Refuse a key of keyword form and an empty key of the object at `trail`,
/// whatever object it is.
fn screen_written_key(name: &str, trail: &Trail<'_>) -> Result<(), CompactKeyError> {
    if is_keyword_form(name) {
        return Err(CompactKeyError::KeywordFormKey { path: trail.pointer_to(name) });
    }
    if name.is_empty() {
        return Err(CompactKeyError::EmptyKey { path: trail.pointer_to(name) });
    }
    Ok(())
}

/// Whether a key has the form of a JSON-LD keyword without being one (JSON-LD
/// 1.1 section 9.1), which expansion ignores.
fn is_keyword_form(member: &str) -> bool {
    is_keyword_like(member) && !is_keyword(member)
}

/// Whether a value object's `@language` is the string `"@none"`, which names
/// no language outside a language map and is no language tag.
fn names_the_none_language<'n, N: CompactNode<'n>>(value: N) -> bool {
    value.text().is_some_and(|language| language == Keyword::None.into_str())
}

/// Whether a `type` member's value is, or holds, the empty string.
fn names_an_empty_type<'n, N: CompactNode<'n>>(value: N) -> bool {
    match value.shape() {
        NodeShape::String(type_name) => type_name.is_empty(),
        NodeShape::Array(type_names) => type_names.into_iter().any(|type_name| type_name.text().is_some_and(|name| name.is_empty())),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => false,
    }
}

pub mod compact_key_error;
mod object_reading;
mod trail;

#[cfg(test)]
mod tests;
