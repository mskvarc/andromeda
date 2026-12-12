//! What expansion makes of a request before it becomes a document.
//!
//! Both ways of expanding a request end here: the typed walk decides every
//! term against the processed context and writes this tree, and the JSON-LD
//! processor's own expanded document is read into it. One assembly then turns
//! the tree into the written document, so the two ways cannot disagree on
//! anything but the tree itself, which the differential tests compare.
//!
//! The tree keeps exactly what JSON-LD 1.1 expansion produces (value
//! objects, JSON literals, node objects, list objects) with every identifier
//! and IRI still the text expansion produced and every number the exact text
//! it was written with. Two shapes are added. A geometry the transport already
//! read into its positions stays those positions, so a `GeoProperty` of a
//! million positions never becomes a million value objects; its `bbox` and its
//! foreign members stand beside them, the foreign members expanded as the
//! members of any node. An instant member of the typed model stays the instant
//! it is, so it is not spelled only for assembly to read the spelling back.

use crate::member_name::MemberName;
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_entity::literal::Direction;
use andromeda_ngsi_ld_geometry::{bounding_box::BoundingBox, form::GeometryForm};
use andromeda_ngsi_ld_lexicon::time::date_time::{NgsiLdDateTime, NgsiLdDateTimeError};
use chrono::{DateTime, Utc};
use compact_str::CompactString;
use indexmap::IndexMap;
use std::collections::HashSet;

/// The members of a node up to which looking for a repeated name compares
/// each name with those before it, allocating nothing, rather than indexing
/// them: as many comparisons as a search for each added name makes.
const SEARCHED_MEMBERS: usize = 64;

/// One expanded item: what JSON-LD 1.1 expansion yields in a value position.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ExpandedItem {
    /// A value object (`@value`, with `@type`, `@language` or `@direction`).
    Value(ValueObject),
    /// A JSON literal (`"@type": "@json"`), carried verbatim.
    Json(JsonLiteral),
    /// A node object or a node reference.
    Node(ExpandedNode),
    /// A list object (`@list`), in order.
    List(Vec<ExpandedItem>),
    /// A `GeoJSON` geometry the transport already read into its positions; it
    /// stands for the `GeoJSON` node expansion makes of that geometry.
    Geometry(Box<ExpandedGeometry>),
}

/// A `GeoJSON` geometry read into its positions, with the members written
/// beside them (IETF RFC 7946 sections 5 and 6.1).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExpandedGeometry {
    /// The positions.
    pub form: GeometryForm,
    /// The `@id` the geometry's `id`, `@id` or alias of `@id` expanded to.
    pub id: Option<String>,
    /// The `bbox`, when one was written.
    pub bbox: Option<BoundingBox>,
    /// The foreign members by expanded name, each with its values in order.
    pub foreign: Vec<(MemberName, Vec<ExpandedItem>)>,
}

impl ExpandedGeometry {
    /// A geometry of positions alone.
    #[must_use]
    pub(crate) const fn bare(form: GeometryForm) -> ExpandedGeometry {
        ExpandedGeometry {
            form,
            id: None,
            bbox: None,
            foreign: Vec::new(),
        }
    }
}

/// The scalar of a value object. A number's text or a string of 24 bytes or
/// fewer is held inline, with no heap allocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Scalar {
    /// A number, as the exact text it was written with.
    Number(CompactString),
    /// A string.
    String(CompactString),
    /// A boolean.
    Boolean(bool),
    /// An instant the typed model holds. It stands for the string the broker
    /// spells it with, and is never spelled only to be read back.
    Instant(DateTime<Utc>),
}

/// A value object.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ValueObject {
    /// The value.
    pub scalar: Scalar,
    /// The expanded datatype IRI of `@type`.
    pub datatype: Option<String>,
    /// The `@language` tag.
    pub language: Option<String>,
    /// The `@direction`.
    pub direction: Option<Direction>,
}

impl ValueObject {
    /// An untyped, untagged value object.
    #[must_use]
    pub(crate) const fn plain(scalar: Scalar) -> ValueObject {
        ValueObject {
            scalar,
            datatype: None,
            language: None,
            direction: None,
        }
    }

    /// The string of the value object, when it holds a string.
    #[must_use]
    pub(crate) fn as_str(&self) -> Option<&str> {
        match &self.scalar {
            Scalar::String(text) => Some(text.as_str()),
            Scalar::Number(_) | Scalar::Boolean(_) | Scalar::Instant(_) => None,
        }
    }

    /// The NGSI-LD `DateTime` the value object holds: its instant, or the one
    /// its string names; `None` for a number or a boolean. The typed model
    /// reads every instant it holds as an NGSI-LD `DateTime`, so an instant is
    /// the one its spelling names.
    #[must_use]
    pub(crate) fn date_time(&self) -> Option<Result<NgsiLdDateTime, NgsiLdDateTimeError>> {
        match &self.scalar {
            Scalar::Instant(instant) => Some(NgsiLdDateTime::normalise(*instant)),
            Scalar::String(text) => Some(text.parse()),
            Scalar::Number(_) | Scalar::Boolean(_) => None,
        }
    }
}

/// A node object.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ExpandedNode {
    /// The `@id`, as expansion produced it.
    pub id: Option<String>,
    /// The `@type` entries, as expanded IRIs, in order.
    pub types: Vec<String>,
    /// The members by expanded name, each with its values in order. A name
    /// two keys expanded to holds the values of both, in key order, once the
    /// node is built ([`ExpandedNode::merge_repeated_names`]).
    pub members: Vec<(MemberName, Vec<ExpandedItem>)>,
}

impl ExpandedNode {
    /// Add `values` as the member `name`, after the members added before it;
    /// a name added twice is merged once the node is built.
    pub(crate) fn add_member(&mut self, name: MemberName, values: Vec<ExpandedItem>) {
        self.members.push((name, values));
    }

    /// Merge the members added under one name into the first of them, their
    /// values in the order they were added. A node of many members is merged
    /// in time linear in them, and a node repeating no name is left as it
    /// is.
    pub(crate) fn merge_repeated_names(&mut self) {
        if !self.repeats_a_name() {
            return;
        }
        let mut merged: IndexMap<MemberName, Vec<ExpandedItem>> = IndexMap::with_capacity(self.members.len());
        for (name, values) in self.members.drain(..) {
            merged.entry(name).or_default().extend(values);
        }
        self.members.extend(merged);
    }

    /// Whether two members of the node carry one name.
    fn repeats_a_name(&self) -> bool {
        if self.members.len() <= SEARCHED_MEMBERS {
            return self
                .members
                .iter()
                .enumerate()
                .any(|(at, (name, _))| self.members.iter().take(at).any(|(earlier, _)| earlier == name));
        }
        let mut seen = HashSet::with_capacity(self.members.len());
        !self.members.iter().all(|(name, _)| seen.insert(name.as_str()))
    }

    /// Whether the node carries an identifier and nothing else.
    #[must_use]
    pub(crate) const fn is_reference(&self) -> bool {
        self.id.is_some() && self.types.is_empty() && self.members.is_empty()
    }

    /// The values of the member `name`, when the node carries it.
    #[must_use]
    pub(crate) fn member(&self, name: &str) -> Option<&[ExpandedItem]> {
        self.members.iter().find(|(existing, _)| *existing == name).map(|(_, values)| values.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        expanded_tree::{ExpandedItem, ExpandedNode, Scalar, ValueObject},
        member_name::MemberName,
    };
    use jsonld::{Id, Term};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    #[test]
    fn two_keys_expanding_to_one_name_share_one_member_in_key_order() {
        let mut node = ExpandedNode::default();
        let first = ExpandedItem::Value(ValueObject::plain(Scalar::Boolean(true)));
        let second = ExpandedItem::Value(ValueObject::plain(Scalar::Boolean(false)));
        node.add_member(MemberName::Spelled("https://ex.org/a"), vec![first.clone()]);
        node.add_member(MemberName::Spelled("https://ex.org/b"), vec![first.clone()]);
        node.add_member(MemberName::Spelled("https://ex.org/a"), vec![second.clone()]);
        node.merge_repeated_names();

        pretty_assertions::assert_eq!(node.member("https://ex.org/a"), Some([first.clone(), second].as_slice()));
        pretty_assertions::assert_eq!(node.member("https://ex.org/b"), Some([first].as_slice()));
        pretty_assertions::assert_eq!(node.members.len(), 2);
    }

    /// A node of more members than are compared name by name is merged
    /// through an index, each name kept once in the order it first came.
    /// Indexing 200,000 names, and the same names added twice, costs a
    /// fraction of a second, where looking each added name up among those
    /// added before it makes about 6 x 10^10 name comparisons, minutes of
    /// work: the bound sits more than an order of magnitude from each.
    #[test]
    fn a_node_of_many_members_keeps_each_name_once_in_the_order_it_came() {
        const MEMBERS: usize = 200_000;
        const BOUND: Duration = Duration::from_secs(6);
        let text = |index: usize| format!("https://ex.org/m{index}");
        let name = |index: usize| MemberName::Expanded(Arc::new(Term::Id(Id::from_string(text(index)))));
        let value = || vec![ExpandedItem::Value(ValueObject::plain(Scalar::Boolean(true)))];
        let started = Instant::now();
        let mut distinct = ExpandedNode::default();
        (0..MEMBERS).for_each(|index| distinct.add_member(name(index), value()));
        distinct.merge_repeated_names();
        let mut repeating = ExpandedNode::default();
        (0..MEMBERS).chain(0..MEMBERS).for_each(|index| repeating.add_member(name(index), value()));
        repeating.merge_repeated_names();
        let elapsed = started.elapsed();
        assert!(elapsed < BOUND, "merging nodes of {MEMBERS} members took {elapsed:?}");
        pretty_assertions::assert_eq!(distinct.members.len(), MEMBERS);
        pretty_assertions::assert_eq!(repeating.members.len(), MEMBERS);
        assert!(
            repeating
                .members
                .iter()
                .enumerate()
                .all(|(index, (key, values))| *key == *text(index) && values.len() == 2)
        );
    }

    #[test]
    fn a_node_with_only_an_identifier_is_a_reference() {
        let reference = ExpandedNode {
            id: Some("urn:ngsi-ld:Building:1".to_owned()),
            ..ExpandedNode::default()
        };
        assert!(reference.is_reference());
        assert!(!ExpandedNode::default().is_reference());
    }
}
