//! What one request works out about a name the model holds as text, each part
//! on first use.
//!
//! Attribute names, the member names of structured values, entity and node
//! types, `objectType` and `valueType` references, vocab terms and datatypes
//! are held by the model as text whose grammar admits terms and compact IRIs,
//! so none is an IRI by type. The same names recur in every entity of a page.
//! Each is parsed into the term JSON-LD reads it as once, and every answer the
//! walk asks the JSON-LD library about it is remembered beside it: its key as
//! an attribute and as a member per value shape, what it compacts to as an
//! `@type` value, and what it compacts to as a node reference under each key.
//! An answer is a function of the name, the shape asked about and the
//! request's context alone, so a remembered answer is the library's.

use crate::{
    compacted::Compacted,
    node_target::node_identifier,
    reserved_terms::IriTerm,
    selection::{Selection, TypeValue},
    shape_view::ShapeView,
    undecidable::Undecidable,
    value_shape::Shape,
};
use dashmap::DashMap;
use foldhash::fast::RandomState;
use jsonld::Term;
use std::{
    hash::Hash,
    sync::{Arc, OnceLock},
};

/// A node reference compacted under one key.
type ReferenceValue = Result<Compacted<'static>, Undecidable>;

/// The answers kept for one name: few, and read far more often than added, so
/// it is split into two shards where a map is split into one per core.
type SmallMap<K, V> = DashMap<K, V, RandomState>;

/// An empty [`SmallMap`].
fn small_map<K: Eq + Hash, V>() -> SmallMap<K, V> {
    DashMap::with_hasher_and_shard_amount(RandomState::default(), 2)
}

/// What one request has worked out about one name.
#[derive(Debug)]
pub(crate) struct NameFacts {
    /// The name as JSON-LD reads it: an IRI, a blank node identifier, or text
    /// kept as an invalid identifier.
    term: IriTerm,
    /// The key of the attribute the name is, for its instance nodes.
    attribute_key: OnceLock<Selection>,
    /// What the name compacts to as an `@type` value.
    type_value: OnceLock<TypeValue>,
    /// The key of the name as a member, by the shape of its value.
    member_keys: SmallMap<Shape<Box<str>>, Selection>,
    /// The name as a node reference, compacted under each key it was
    /// written under.
    reference_values: SmallMap<Arc<str>, ReferenceValue>,
}

impl NameFacts {
    /// The facts of `name`, of which only its term is known.
    fn parsed(name: &str) -> NameFacts {
        NameFacts {
            term: Term::Id(node_identifier(name)),
            attribute_key: OnceLock::new(),
            type_value: OnceLock::new(),
            member_keys: small_map(),
            reference_values: small_map(),
        }
    }

    /// The name as JSON-LD reads it.
    pub(crate) const fn term(&self) -> &IriTerm {
        &self.term
    }

    /// The key of the attribute the name is, selected by `select` the first
    /// time.
    pub(crate) fn attribute_key(&self, select: impl FnOnce(&IriTerm) -> Selection) -> Selection {
        self.attribute_key.get_or_init(|| select(&self.term)).clone()
    }

    /// What the name compacts to as an `@type` value, compacted by `compact`
    /// the first time.
    pub(crate) fn type_value(&self, compact: impl FnOnce(&IriTerm) -> TypeValue) -> TypeValue {
        self.type_value.get_or_init(|| compact(&self.term)).clone()
    }

    /// The key of the name as a member holding a value of `shape`, selected
    /// by `select` the first time.
    pub(crate) fn member_key(&self, shape: Shape<&str>, select: impl FnOnce(&IriTerm) -> Selection) -> Selection {
        if let Some(selection) = self.member_keys.get(&shape as &dyn ShapeView) {
            return selection.value().clone();
        }
        let selection = select(&self.term);
        self.member_keys.insert(shape.into_key(), selection.clone());
        selection
    }

    /// The name as a node reference compacted under `key`, compacted by
    /// `compact` the first time.
    pub(crate) fn reference_value(&self, key: &str, compact: impl FnOnce() -> ReferenceValue) -> ReferenceValue {
        if let Some(value) = self.reference_values.get(key) {
            return value.value().clone();
        }
        let value = compact();
        self.reference_values.insert(Arc::from(key), value.clone());
        value
    }
}

/// The facts of every name one request has met.
#[derive(Debug)]
pub(crate) struct NamedTerms(
    /// The facts, by name. Hashed with foldhash, the hasher the JSON-LD
    /// processor keys the request context's own term definitions with.
    DashMap<Box<str>, Arc<NameFacts>, RandomState>,
);

impl NamedTerms {
    /// No name met yet.
    pub(crate) fn new() -> NamedTerms {
        NamedTerms(DashMap::with_hasher(RandomState::default()))
    }

    /// Read the facts of `name` with `read`, parsing the name the first time.
    ///
    /// `read` runs while the name's shard is held for reading, so it must not
    /// read the facts of another name.
    pub(crate) fn with<R>(&self, name: &str, read: impl FnOnce(&NameFacts) -> R) -> R {
        self.held(name, |facts| read(facts))
    }

    /// The facts of `name`, shared, parsing the name the first time.
    pub(crate) fn shared(&self, name: &str) -> Arc<NameFacts> {
        self.held(name, Arc::clone)
    }

    /// Read the entry of `name` with `read`, parsing the name the first time.
    fn held<R>(&self, name: &str, read: impl FnOnce(&Arc<NameFacts>) -> R) -> R {
        if let Some(facts) = self.0.get(name) {
            return read(facts.value());
        }
        let facts = self.0.entry(Box::from(name)).or_insert_with(|| Arc::new(NameFacts::parsed(name))).downgrade();
        read(facts.value())
    }
}
