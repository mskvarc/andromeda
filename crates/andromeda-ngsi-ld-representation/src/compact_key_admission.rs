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
//! - `@index` beside `@set`, which expansion drops with the set object it
//!   reads as its values (section 9.7, Expansion Algorithm step 17.2);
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
//! A member name is held to the same keyword rule by [`screen_member_name`]: a
//! name the context aliases to a dropped keyword, and, at the top level of a
//! document, one aliased to `@list`, which expansion drops there (Expansion
//! Algorithm step 13.4.11.1). The top level of a document and the names of its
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
    compact_key_admission::object_reading::{NodeKey, ObjectKind, node_key},
    compact_node::{CompactNode, NodeMembers, NodeShape},
    expansion_key_terms::{ExpansionKeyTerms, TermReading},
};
use andromeda_ngsi_ld_number::json_value::json_pointer::{JsonPointer, JsonPointerSegment};
use jsonld_syntax::{Keyword, is_keyword, is_keyword_like};
use thiserror::Error;

/// A key, or a null, a compact document cannot be written with.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CompactKeyError {
    /// A key has the form of a JSON-LD keyword without being one (clause
    /// 4.6.4).
    #[error(
        "the key at {path} has the form of a JSON-LD keyword without being one; JSON-LD expansion drops such a key, so it could not be returned as written"
    )]
    KeywordFormKey {
        /// Where the key stands, the key itself last.
        path: JsonPointer,
    },
    /// A key inside an attribute is empty (clause 4.6.4).
    #[error("the key at {path} is empty; JSON-LD expansion turns it into the @vocab IRI itself, which compaction cannot return as an empty key")]
    EmptyKey {
        /// Where the key stands, the key itself last.
        path: JsonPointer,
    },
    /// A `type` inside an attribute is empty (clause 4.6.4).
    #[error("the type at {path} is empty; JSON-LD expansion turns it into the @vocab IRI itself, which compaction cannot return as an empty type")]
    EmptyType {
        /// Where the `type` member stands.
        path: JsonPointer,
    },
    /// A key of a node object stands for a keyword JSON-LD expansion drops
    /// from a node object (clause 4.6.4).
    #[error(
        "the key at {path} stands for the JSON-LD keyword {keyword}, which JSON-LD expansion drops from a node object; a node object keeps terms, IRIs and the keywords @id, @type, @graph, @included, @reverse, @index and @nest, so the member could not be returned as written"
    )]
    DroppedKeyword {
        /// Where the key stands, the key itself last.
        path: JsonPointer,
        /// The keyword the key stands for.
        keyword: Keyword,
    },
    /// A key standing for `@index` beside `@set` (clause 4.6.4).
    #[error(
        "the key at {path} stands for the JSON-LD keyword @index beside @set, which JSON-LD expansion drops when it reads the set object as its values; an index is kept on a node, value or list object, so it could not be returned as written"
    )]
    DroppedSetIndex {
        /// Where the key stands, the key itself last.
        path: JsonPointer,
    },
    /// A member at the top level of a document stands for `@list` (clause
    /// 4.6.4).
    #[error(
        "the member at {path} stands for the JSON-LD keyword @list, which JSON-LD expansion drops at the top level of a document; a list is kept as the value of an attribute, so the member could not be returned as written"
    )]
    DroppedTopLevelList {
        /// Where the member stands, its name last.
        path: JsonPointer,
    },
    /// A JSON `null` stands inside a written value (clauses 4.5.0, 5.2.1 and
    /// 5.5.4).
    #[error(
        "the value at {path} is a JSON null, which JSON-LD expansion drops, so it could not be returned as written; a null value is written as the JSON literal {{\"@type\": \"@json\", \"@value\": null}}, and a removal in a merge as the NGSI-LD Null"
    )]
    NullValue {
        /// Where the null stands.
        path: JsonPointer,
    },
}

impl CompactKeyError {
    /// The same refusal located by `relocate`, for a walk handed one part of a
    /// document that reports from that part.
    #[must_use]
    pub fn relocated(self, relocate: impl FnOnce(&JsonPointer) -> JsonPointer) -> CompactKeyError {
        match self {
            CompactKeyError::KeywordFormKey { path } => CompactKeyError::KeywordFormKey { path: relocate(&path) },
            CompactKeyError::EmptyKey { path } => CompactKeyError::EmptyKey { path: relocate(&path) },
            CompactKeyError::EmptyType { path } => CompactKeyError::EmptyType { path: relocate(&path) },
            CompactKeyError::DroppedKeyword { path, keyword } => CompactKeyError::DroppedKeyword {
                path: relocate(&path),
                keyword,
            },
            CompactKeyError::DroppedSetIndex { path } => CompactKeyError::DroppedSetIndex { path: relocate(&path) },
            CompactKeyError::DroppedTopLevelList { path } => CompactKeyError::DroppedTopLevelList { path: relocate(&path) },
            CompactKeyError::NullValue { path } => CompactKeyError::NullValue { path: relocate(&path) },
        }
    }
}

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
    let mut path = Vec::new();
    screen_slot(value, Slot::Node, terms, &mut path)
}

/// Refuse the first key or null the rules do not admit in the value of a
/// member written under `name`, read as the term `name` reads it: not at all
/// under a term typed `@json`, as a map under one whose container keys it.
///
/// # Errors
///
/// As [`screen_keys_in_nested_value`].
pub fn screen_keys_under_term<'n, N: CompactNode<'n>>(name: &str, value: N, terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    let mut path = Vec::new();
    match slot_under(name, terms) {
        Some(slot) => screen_slot(value, slot, terms, &mut path),
        None => Ok(()),
    }
}

/// Refuse a member name, standing where `standing` says, that expansion would
/// drop: a name of keyword form, an empty name, a name the context aliases to
/// a keyword a node object drops, and at the top level of a document a name
/// aliased to `@list`.
///
/// # Errors
///
/// Returns the [`CompactKeyError`] of the name, located as `/` and the name.
pub fn screen_member_name(name: &str, standing: NameStanding, terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    let path = pointer_to(&[], name);
    if is_keyword_form(name) {
        return Err(CompactKeyError::KeywordFormKey { path });
    }
    if name.is_empty() {
        return Err(CompactKeyError::EmptyKey { path });
    }
    match (terms.keyword_of(name), standing) {
        (Some(Keyword::List), NameStanding::DocumentTop) => Err(CompactKeyError::DroppedTopLevelList { path }),
        (Some(keyword), NameStanding::DocumentTop | NameStanding::Attribute) => refuse_dropped(keyword, path),
        (None, NameStanding::DocumentTop | NameStanding::Attribute) => Ok(()),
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

/// The refusal of a key at `path` standing for `keyword` in a node object,
/// when expansion drops it there.
fn refuse_dropped(keyword: Keyword, path: JsonPointer) -> Result<(), CompactKeyError> {
    match node_key(keyword) {
        NodeKey::Dropped => Err(CompactKeyError::DroppedKeyword { path, keyword }),
        NodeKey::Kept | NodeKey::Classifies | NodeKey::Context => Ok(()),
    }
}

/// How the value of a member written under `name` is read; none where the
/// processor keeps it as written.
fn slot_under(name: &str, terms: &ExpansionKeyTerms) -> Option<Slot> {
    match terms.reading_of(name) {
        Some(TermReading::Keyword(Keyword::Context | Keyword::Value) | TermReading::Literal) => None,
        Some(TermReading::Keyword(_)) | None => Some(Slot::Node),
        Some(TermReading::LanguageMap) => Some(Slot::LanguageMap),
        Some(TermReading::KeyedMap) => Some(Slot::KeyedMap),
    }
}

/// The pointer segment naming the member `name`.
fn member_segment(name: &str) -> JsonPointerSegment {
    JsonPointerSegment::Member(Box::from(name))
}

/// Walk one value below the top level: an object read as `slot` says, or
/// every element of an array, each read as JSON-LD.
fn screen_slot<'n, N: CompactNode<'n>>(value: N, slot: Slot, terms: &ExpansionKeyTerms, path: &mut Vec<JsonPointerSegment>) -> Result<(), CompactKeyError> {
    match value.shape() {
        NodeShape::Null => Err(CompactKeyError::NullValue { path: pointer_at(path) }),
        NodeShape::Array(items) => items.into_iter().enumerate().try_for_each(|(index, item)| {
            path.push(JsonPointerSegment::Index(index));
            let outcome = screen_slot(item, Slot::Node, terms, path);
            path.pop();
            outcome
        }),
        NodeShape::Object(members) => match slot {
            Slot::Node => screen_object(&members, terms, path),
            Slot::LanguageMap => screen_map_values(&members, terms, path),
            Slot::KeyedMap => {
                members.iter().try_for_each(|(name, _)| screen_written_key(name, path))?;
                screen_map_values(&members, terms, path)
            }
        },
        NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Geometry(_) => Ok(()),
    }
}

/// Walk the values of a map whose keys are no terms, each read as JSON-LD.
fn screen_map_values<'n, N: CompactNode<'n>>(
    members: &NodeMembers<'n, N>,
    terms: &ExpansionKeyTerms,
    path: &mut Vec<JsonPointerSegment>,
) -> Result<(), CompactKeyError> {
    members.iter().try_for_each(|(name, value)| {
        path.push(member_segment(name));
        let outcome = screen_slot(value, Slot::Node, terms, path);
        path.pop();
        outcome
    })
}

/// Refuse an object read as JSON-LD that carries a key the rules refuse, and
/// descend into everything it holds the processor expands.
fn screen_object<'n, N: CompactNode<'n>>(
    members: &NodeMembers<'n, N>,
    terms: &ExpansionKeyTerms,
    path: &mut Vec<JsonPointerSegment>,
) -> Result<(), CompactKeyError> {
    let kind = ObjectKind::of(members, terms);
    members.iter().try_for_each(|(name, value)| screen_key(name, value, kind, terms, path))?;
    let literal = kind == ObjectKind::Value && is_json_literal(members, terms);
    members.iter().try_for_each(|(name, value)| {
        path.push(member_segment(name));
        let outcome = match terms.keyword_of(name) {
            Some(Keyword::Value) if literal => Ok(()),
            Some(Keyword::Value) if value.is_null() => Err(CompactKeyError::NullValue { path: pointer_at(path) }),
            Some(_) | None => slot_under(name, terms).map_or(Ok(()), |slot| screen_slot(value, slot, terms, path)),
        };
        path.pop();
        outcome
    })
}

/// Whether a value object holding `members` is a JSON literal, its `@type`
/// standing for `@json` (JSON-LD 1.1 API, Expansion Algorithm step 13.4.7.1).
fn is_json_literal<'n, N: CompactNode<'n>>(members: &NodeMembers<'n, N>, terms: &ExpansionKeyTerms) -> bool {
    members
        .iter()
        .any(|(name, value)| terms.keyword_of(name) == Some(Keyword::Type) && value.text().is_some_and(|typ| terms.keyword_of(&typ) == Some(Keyword::Json)))
}

/// Refuse one key of an object read as `kind` that expansion would drop or
/// rewrite past recovery.
fn screen_key<'n, N: CompactNode<'n>>(
    name: &str,
    value: N,
    kind: ObjectKind,
    terms: &ExpansionKeyTerms,
    path: &[JsonPointerSegment],
) -> Result<(), CompactKeyError> {
    screen_written_key(name, path)?;
    let keyword = terms.keyword_of(name);
    if keyword == Some(Keyword::Type) && names_an_empty_type(value) {
        return Err(CompactKeyError::EmptyType { path: pointer_to(path, name) });
    }
    match (kind, keyword) {
        (ObjectKind::Node, Some(keyword)) => refuse_dropped(keyword, pointer_to(path, name)),
        (ObjectKind::Set, Some(Keyword::Index)) => Err(CompactKeyError::DroppedSetIndex { path: pointer_to(path, name) }),
        (ObjectKind::Value | ObjectKind::List | ObjectKind::Set, Some(_))
        | (ObjectKind::Value | ObjectKind::List | ObjectKind::Set | ObjectKind::Node, None) => Ok(()),
    }
}

/// Refuse a key of keyword form and an empty key, whatever object holds them.
fn screen_written_key(name: &str, path: &[JsonPointerSegment]) -> Result<(), CompactKeyError> {
    if is_keyword_form(name) {
        return Err(CompactKeyError::KeywordFormKey { path: pointer_to(path, name) });
    }
    if name.is_empty() {
        return Err(CompactKeyError::EmptyKey { path: pointer_to(path, name) });
    }
    Ok(())
}

/// Whether a key has the form of a JSON-LD keyword without being one (JSON-LD
/// 1.1 section 9.1), which expansion ignores.
fn is_keyword_form(member: &str) -> bool {
    is_keyword_like(member) && !is_keyword(member)
}

/// Whether a `type` member's value is, or holds, the empty string.
fn names_an_empty_type<'n, N: CompactNode<'n>>(value: N) -> bool {
    match value.shape() {
        NodeShape::String(type_name) => type_name.is_empty(),
        NodeShape::Array(type_names) => type_names.into_iter().any(|type_name| type_name.text().is_some_and(|name| name.is_empty())),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => false,
    }
}

/// The pointer to the value standing at `path`.
fn pointer_at(path: &[JsonPointerSegment]) -> JsonPointer {
    JsonPointer::from_segments(path.to_vec())
}

/// The pointer to the key `member` of the object standing at `path`.
fn pointer_to(path: &[JsonPointerSegment], member: &str) -> JsonPointer {
    JsonPointer::from_segments(path.iter().cloned().chain([member_segment(member)]).collect())
}

mod object_reading;

#[cfg(test)]
mod tests;
