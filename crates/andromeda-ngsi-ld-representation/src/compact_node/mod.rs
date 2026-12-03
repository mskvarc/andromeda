//! One node of a compact NGSI-LD document, whatever holds it.
//!
//! A compact document reaches the broker as text (a request body, a peer's
//! answer, a notification), and the term walk of compaction writes one as a
//! tree of its own, in which a `GeoProperty` geometry stays the typed geometry
//! it was held as. The representation rules of this crate and the compact
//! model's reading of entities and attribute members are stated once over this
//! view, so the rules that decide what a member is (an attribute instance of
//! which family, a concise value, a node no clause admits) cannot differ
//! between a request and a compacted entity.
//!
//! A node is a borrowed handle, copied freely; looking at one yields the
//! handles of its elements or members, in the order they were written. A node
//! read through layers (aliases, containers, members the broker generates)
//! hands its children up one at a time: each layer adapts the children of the
//! layer below as they are taken, so reading an array or an object through any
//! number of layers allocates no more than what holds the document and the one
//! vector the outermost [`CompactNode::shape`] collects, reserved once, under
//! any context. A member under a container term is told apart by its
//! [`NodeKind`], and walked only when it is the array or the object its
//! container reshapes, so three shapes add to that, each by the vector the
//! text reader fills with the children of the member:
//!
//! - A member under a `@nest` alias that holds an object: its members are
//!   read from that object, the collected vector grows when the members
//!   lifted out of such objects outnumber the members written, and a `@nest`
//!   object nested in more than two enclosing ones holds the members still to
//!   be read of the enclosing objects on the heap.
//! - A member under a `@set` term that holds an array of several elements: the
//!   array is walked to count them and handed up as written, to be walked
//!   again by whoever reads it.
//! - A member under a map term that holds an object of several keys: the
//!   object is walked to count them and handed up as the array of its values,
//!   to be walked again when that array is read; that array reserves one
//!   element for each key and grows when a key holds an array of several.

pub mod aliased_node;
pub mod bounded_piece;
pub mod compact_member_name;
pub mod contained_node;
pub mod context_node;
pub mod context_reading;
mod piece_node;
pub mod produced_node;

use crate::{
    compact_node::{compact_member_name::CompactMemberName, context_reading::ContextReading},
    value_budget::ValueBudget,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_geometry::{form::GeometryForm, geometry_census::GeometryPositionLimit, member_naming::MemberNaming, written_geometry::WrittenGeometry};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, uri::Uri};
use andromeda_ngsi_ld_vocabulary::{keyword, ngsi_ld_null::is_ngsi_ld_null};
use serde::de::{DeserializeOwned, DeserializeSeed};
use std::{borrow::Cow, iter::Map, marker::PhantomData, slice::Iter, vec::IntoIter};

/// The elements or members a walk hands over, with the room the one vector
/// collecting them reserves.
pub trait WalkedChildren: Iterator {
    /// How many children the vector collecting them reserves room for. By
    /// default the upper bound of the size hint, or its lower bound without
    /// one; a layer whose children cannot be bounded (a member under a `@nest`
    /// alias stands for any number of members) gives the count of the children
    /// written below it, which the children it hands over match unless a
    /// member stands for several.
    fn reservation(&self) -> usize {
        let (lower, upper) = self.size_hint();
        upper.unwrap_or(lower)
    }
}

impl<T> WalkedChildren for IntoIter<T> {}

impl<T> WalkedChildren for Iter<'_, T> {}

impl<B, I: Iterator, F: FnMut(I::Item) -> B> WalkedChildren for Map<I, F> {}

/// One node of a compact JSON document.
pub trait CompactNode<'n>: Copy + 'n {
    /// The elements of an array node, in order, each read as it is taken.
    type Elements: WalkedChildren<Item = Self>;

    /// The members of an object node, in written order, each read as it is
    /// taken.
    type Members: WalkedChildren<Item = (CompactMemberName<'n>, Self)>;

    /// What the node is, its elements or members handed over one at a time.
    ///
    /// A node read through a layer adapts the walk of the node below it, so
    /// nothing is collected on the way up a stack of layers.
    fn walk(self) -> NodeShape<'n, Self::Elements, Self::Members>;

    /// What the node is, its elements or members collected into the one
    /// vector a reading of an array or an object allocates beyond what holds
    /// the document.
    fn shape(self) -> NodeShape<'n, Vec<Self>, NodeMembers<'n, Self>> {
        self.walk().map_children(collected, |members| NodeMembers::new(collected(members)))
    }

    /// The node as a JSON literal of its own.
    ///
    /// # Errors
    ///
    /// Returns the [`JsonLiteralError`] of a node no JSON literal admits.
    fn literal(self) -> Result<JsonLiteral, JsonLiteralError>;

    /// The node decoded by `seed`, a string handed over as the string it is.
    ///
    /// # Errors
    ///
    /// Returns the decoding's own error for a node `seed` refuses.
    fn decoded_by<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<T, serde_json::Error>;

    /// The node decoded as a `T`, a string handed over as the string it is.
    ///
    /// # Errors
    ///
    /// Returns the decoding's own error for a node that is no `T`.
    fn decoded<T: DeserializeOwned>(self) -> Result<T, serde_json::Error> {
        self.decoded_by(PhantomData::<T>)
    }

    /// The values of the entity this node belongs to that may still be
    /// recorded, when the document is read against the entity value limit.
    fn value_budget(self) -> Option<&'n ValueBudget> {
        None
    }

    /// The URI a string node decodes as, when whoever wrote the node held
    /// that URI typed and wrote its stored spelling: a reader takes it
    /// without parsing the text again. `None` for every other node, and for
    /// every node of a document read from text.
    fn stored_uri(self) -> Option<&'n Uri> {
        None
    }

    /// The entity type name a string node is, when its writer checked it
    /// against the name grammar (clause 4.6.2): a reader takes the name
    /// without checking the string again. A node of text carries none.
    fn checked_type_name(self) -> Option<&'n EntityTypeName> {
        None
    }

    /// The entity type names an array node is, owned by the reader, when its
    /// writer checked every element against the name grammar (clause 4.6.2)
    /// and there is at least one: a reader takes the names without walking
    /// the array or checking its strings again. A node of text carries none,
    /// and is asked without being walked, so its reader decodes its text once.
    fn checked_type_names(self) -> Option<Vec<EntityTypeName>> {
        None
    }

    /// The node decoded by `seed` as a typed member whose objects hold core
    /// terms of their own, the names of their members and the strings of
    /// their `type` members read through `reading`.
    ///
    /// A layer the node is read through adds its aliases or its containers to
    /// `reading` and hands it down; the node below every layer is decoded
    /// through what has gathered, or by `seed` alone when that reads every
    /// name as written.
    ///
    /// # Errors
    ///
    /// Returns the decoding's own error for a node `seed` refuses.
    fn decoded_through<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S, reading: ContextReading<'_>) -> Result<T, serde_json::Error> {
        if reading.reads_as_written() {
            self.decoded_by(seed)
        } else {
            self.decoded_by(reading.typed_member_seed(seed))
        }
    }

    /// The node decoded by `seed` as a typed member whose objects hold core
    /// terms of their own (an `objectList` entry's `object`, a geometry's
    /// `type`), each read under the core term the context writes it as
    /// (JSON-LD 1.1 API section 6.2.2) and without the container of its term.
    ///
    /// # Errors
    ///
    /// Returns the decoding's own error for a node `seed` refuses.
    fn decoded_through_terms<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<T, serde_json::Error> {
        self.decoded_through(seed, ContextReading::of_typed_member())
    }

    /// The positions a geometry the node holds is read up to, when the
    /// document is read against the geometry position limit.
    fn geometry_limit(self) -> Option<GeometryPositionLimit> {
        None
    }

    /// The node read as a written `GeoJSON` geometry object (IETF RFC 7946
    /// section 3.1) of an NGSI-LD document, its member names read through the
    /// terms of its context as [`CompactNode::decoded_through_terms`] reads
    /// them, and its keyword spellings `@type` and `@id` read as its members
    /// `type` and `id` (clause 4.4).
    ///
    /// # Errors
    ///
    /// Returns the geometry reader's error for a node that is no geometry
    /// object.
    fn read_geometry(self) -> Result<WrittenGeometry, serde_json::Error> {
        self.decoded_through_terms(WrittenGeometry::within(self.geometry_limit(), MemberNaming::NgsiLdDocument))
    }

    /// Whether the node is JSON `null`. A node answers without collecting the
    /// elements or members of an array or an object.
    fn is_null(self) -> bool {
        matches!(self.walk(), NodeShape::Null)
    }

    /// What kind of node this is. A node answers without collecting the
    /// elements or members of an array or an object: by default from a walk,
    /// which is that cheap for a node holding its children in place, and over
    /// text from the character the value opens with.
    fn node_kind(self) -> NodeKind {
        match self.walk() {
            NodeShape::Array(_) => NodeKind::Array,
            NodeShape::Object(_) => NodeKind::Object,
            NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Geometry(_) => NodeKind::Leaf,
        }
    }

    /// The member of an object node named `name`; of a name written twice,
    /// the last.
    fn member(self, name: &str) -> Option<Self> {
        match self.walk() {
            NodeShape::Object(members) => members.filter_map(|(member, node)| (member == name).then_some(node)).last(),
            NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => None,
        }
    }

    /// The string the node is, when it is one.
    fn text(self) -> Option<Cow<'n, str>> {
        match self.walk() {
            NodeShape::String(text) => Some(text),
            NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Array(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => None,
        }
    }

    /// Whether the node is the NGSI-LD Null written as a string (clause
    /// 4.5.0).
    fn is_ngsi_ld_null(self) -> bool {
        self.text().is_some_and(|text| is_ngsi_ld_null(&text))
    }

    /// Whether the node, written in place of a whole attribute member, is the
    /// NGSI-LD Null in a spelling JSON-LD expands to the same Null (clause
    /// 4.5.0): the string itself, an array holding it alone (an array of one
    /// element expands as that element), or a node reference whose `@id` is
    /// it, alone or as the one element of an array.
    fn is_member_ngsi_ld_null(self) -> bool {
        match self.walk() {
            NodeShape::Array(items) => only(items).is_some_and(|item| item.is_ngsi_ld_null() || is_null_reference(item)),
            NodeShape::Object(members) => names_the_null(members),
            NodeShape::String(text) => is_ngsi_ld_null(&text),
            NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Geometry(_) => false,
        }
    }
}

/// What kind of node a compact node is, told without walking it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NodeKind {
    /// `null`, a boolean, a number, a string or a held geometry: a node with
    /// no children to walk.
    Leaf,
    /// An array.
    Array,
    /// An object.
    Object,
}

/// What one compact node is, its elements held as `E` and its members as `M`:
/// handed over one at a time by [`CompactNode::walk`], collected by
/// [`CompactNode::shape`].
#[derive(Debug)]
pub enum NodeShape<'n, E, M> {
    /// `null`.
    Null,
    /// `true` or `false`.
    Boolean(bool),
    /// A number, in the spelling it was written with.
    Number(Cow<'n, str>),
    /// A string, unescaped.
    String(Cow<'n, str>),
    /// An array, its elements in order.
    Array(E),
    /// An object, its members in written order.
    Object(M),
    /// A `GeoJSON` geometry object held as the typed geometry it spells.
    Geometry(&'n GeometryForm),
}

impl<'n, E, M> NodeShape<'n, E, M> {
    /// The same shape, its elements held as `elements` makes them and its
    /// members as `members` makes them.
    pub fn map_children<F, G>(self, elements: impl FnOnce(E) -> F, members: impl FnOnce(M) -> G) -> NodeShape<'n, F, G> {
        match self {
            NodeShape::Null => NodeShape::Null,
            NodeShape::Boolean(flag) => NodeShape::Boolean(flag),
            NodeShape::Number(text) => NodeShape::Number(text),
            NodeShape::String(text) => NodeShape::String(text),
            NodeShape::Array(items) => NodeShape::Array(elements(items)),
            NodeShape::Object(fields) => NodeShape::Object(members(fields)),
            NodeShape::Geometry(form) => NodeShape::Geometry(form),
        }
    }
}

/// The members of an object node, in written order.
#[derive(Debug)]
pub struct NodeMembers<'n, N>(Vec<(CompactMemberName<'n>, N)>);

impl<'n, N: Copy> NodeMembers<'n, N> {
    /// The members `members` lists, in that order.
    #[must_use]
    pub const fn new(members: Vec<(CompactMemberName<'n>, N)>) -> NodeMembers<'n, N> {
        NodeMembers(members)
    }

    /// The member named `name`; of a name written twice, the last, as a
    /// parsed object keeps it.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<N> {
        self.0.iter().rev().find_map(|(member, node)| (member == name).then_some(*node))
    }

    /// Whether a member is named `name`.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.0.iter().any(|(member, _)| member == name)
    }

    /// How many members the object has.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the object has no member.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The members, in written order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, N)> {
        self.0.iter().map(|(name, node)| (name.as_str(), *node))
    }
}

impl<'n, N> IntoIterator for NodeMembers<'n, N> {
    type IntoIter = IntoIter<(CompactMemberName<'n>, N)>;
    type Item = (CompactMemberName<'n>, N);

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// What `items` hands over, collected into one vector: as `collect` reserves
/// it when the iterator tells exactly how many it hands over, which keeps the
/// buffer of a vector the iterator drains, and reserved once for its
/// [`WalkedChildren::reservation`] otherwise.
fn collected<T>(items: impl WalkedChildren<Item = T>) -> Vec<T> {
    match items.size_hint() {
        (lower, Some(upper)) if lower == upper => items.collect(),
        (_, Some(_) | None) => {
            let mut collected = Vec::with_capacity(items.reservation());
            collected.extend(items);
            collected
        }
    }
}

/// The one item `items` hands over, when it hands over exactly one.
fn only<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    match (items.next(), items.next()) {
        (Some(item), None) => Some(item),
        (Some(_), Some(_)) | (None, Some(_) | None) => None,
    }
}

/// Whether `node` is an object whose one member is an `@id`, or the `id` the
/// core context aliases it to, naming the NGSI-LD Null.
fn is_null_reference<'n, N: CompactNode<'n>>(node: N) -> bool {
    match node.walk() {
        NodeShape::Object(members) => names_the_null(members),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => false,
    }
}

/// Whether `members` are those of an object whose one member is an `@id`, or
/// the `id` the core context aliases it to, naming the NGSI-LD Null.
fn names_the_null<'n, N: CompactNode<'n>>(members: impl Iterator<Item = (CompactMemberName<'n>, N)>) -> bool {
    only(members).is_some_and(|(name, node)| (name == keyword::ID || name == keyword::ID_ALIAS) && node.is_ngsi_ld_null())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod typed_member_tests;
