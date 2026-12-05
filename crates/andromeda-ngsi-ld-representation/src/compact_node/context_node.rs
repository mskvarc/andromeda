//! A compact node read through the terms of the context it was written under.
//!
//! The containers of the context's terms are undone first, since a container
//! belongs to the term as written, and the aliases are read after. Undoing
//! containers looks every member name up, and a context that gives no term a
//! container has nothing to undo, so a node written under such a context is
//! read through its aliases alone: the container layer is left out of the
//! reading rather than passed through.

use crate::{
    compact_node::{
        CompactNode,
        NodeKind,
        NodeShape,
        WalkedChildren,
        aliased_node::{AliasedElements, AliasedMembers, AliasedNode},
        compact_member_name::CompactMemberName,
        contained_node::{ContainedElements, ContainedMembers, ContainedNode},
        context_reading::ContextReading,
    },
    expansion_key_terms::ExpansionKeyTerms,
    value_budget::ValueBudget,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, uri::Uri};
use serde::de::DeserializeSeed;

/// A compact node read through the terms of its context.
#[derive(Debug, Clone, Copy)]
pub enum ContextNode<'c, N> {
    /// Read through the aliases alone: the context gives no term a container.
    Aliased(AliasedNode<'c, N>),
    /// Read without the containers of the context's terms, then through its
    /// aliases.
    Contained(AliasedNode<'c, ContainedNode<'c, N>>),
}

/// The elements of an array read through the terms of its context.
pub enum ContextElements<'c, 'n, N: CompactNode<'n>> {
    /// Read through the aliases alone.
    Aliased(AliasedElements<'c, N::Elements>),
    /// Read without the containers, then through the aliases.
    Contained(AliasedElements<'c, ContainedElements<'c, 'n, N>>),
}

impl<'c, 'n, N: CompactNode<'n>> Iterator for ContextElements<'c, 'n, N> {
    type Item = ContextNode<'c, N>;

    fn next(&mut self) -> Option<ContextNode<'c, N>> {
        match self {
            ContextElements::Aliased(items) => items.next().map(ContextNode::Aliased),
            ContextElements::Contained(items) => items.next().map(ContextNode::Contained),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            ContextElements::Aliased(items) => items.size_hint(),
            ContextElements::Contained(items) => items.size_hint(),
        }
    }
}

impl<'n, N: CompactNode<'n>> WalkedChildren for ContextElements<'_, 'n, N> {
    fn reservation(&self) -> usize {
        match self {
            ContextElements::Aliased(items) => items.reservation(),
            ContextElements::Contained(items) => items.reservation(),
        }
    }
}

/// The members of an object read through the terms of its context.
pub enum ContextMembers<'c, 'n, N: CompactNode<'n>> {
    /// Read through the aliases alone.
    Aliased(AliasedMembers<'c, N::Members>),
    /// Read without the containers, then through the aliases.
    Contained(AliasedMembers<'c, ContainedMembers<'c, 'n, N>>),
}

impl<'c: 'n, 'n, N: CompactNode<'n>> Iterator for ContextMembers<'c, 'n, N> {
    type Item = (CompactMemberName<'n>, ContextNode<'c, N>);

    fn next(&mut self) -> Option<(CompactMemberName<'n>, ContextNode<'c, N>)> {
        match self {
            ContextMembers::Aliased(members) => members.next().map(|(name, node)| (name, ContextNode::Aliased(node))),
            ContextMembers::Contained(members) => members.next().map(|(name, node)| (name, ContextNode::Contained(node))),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            ContextMembers::Aliased(members) => members.size_hint(),
            ContextMembers::Contained(members) => members.size_hint(),
        }
    }
}

impl<'c: 'n, 'n, N: CompactNode<'n>> WalkedChildren for ContextMembers<'c, 'n, N> {
    fn reservation(&self) -> usize {
        match self {
            ContextMembers::Aliased(members) => members.reservation(),
            ContextMembers::Contained(members) => members.reservation(),
        }
    }
}

impl<'c: 'n, 'n, N: CompactNode<'n>> CompactNode<'n> for ContextNode<'c, N> {
    type Elements = ContextElements<'c, 'n, N>;
    type Members = ContextMembers<'c, 'n, N>;

    fn walk(self) -> NodeShape<'n, ContextElements<'c, 'n, N>, ContextMembers<'c, 'n, N>> {
        match self {
            ContextNode::Aliased(node) => node.walk().map_children(ContextElements::Aliased, ContextMembers::Aliased),
            ContextNode::Contained(node) => node.walk().map_children(ContextElements::Contained, ContextMembers::Contained),
        }
    }

    fn literal(self) -> Result<JsonLiteral, JsonLiteralError> {
        match self {
            ContextNode::Aliased(node) => node.literal(),
            ContextNode::Contained(node) => node.literal(),
        }
    }

    fn decoded_by<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<T, serde_json::Error> {
        match self {
            ContextNode::Aliased(node) => node.decoded_by(seed),
            ContextNode::Contained(node) => node.decoded_by(seed),
        }
    }

    fn is_null(self) -> bool {
        match self {
            ContextNode::Aliased(node) => node.is_null(),
            ContextNode::Contained(node) => node.is_null(),
        }
    }

    fn node_kind(self) -> NodeKind {
        match self {
            ContextNode::Aliased(node) => node.node_kind(),
            ContextNode::Contained(node) => node.node_kind(),
        }
    }

    fn value_budget(self) -> Option<&'n ValueBudget> {
        match self {
            ContextNode::Aliased(node) => node.value_budget(),
            ContextNode::Contained(node) => node.value_budget(),
        }
    }

    fn stored_uri(self) -> Option<&'n Uri> {
        match self {
            ContextNode::Aliased(node) => node.stored_uri(),
            ContextNode::Contained(node) => node.stored_uri(),
        }
    }

    fn checked_type_name(self) -> Option<&'n EntityTypeName> {
        match self {
            ContextNode::Aliased(node) => node.checked_type_name(),
            ContextNode::Contained(node) => node.checked_type_name(),
        }
    }

    fn checked_type_names(self) -> Option<Vec<EntityTypeName>> {
        match self {
            ContextNode::Aliased(node) => node.checked_type_names(),
            ContextNode::Contained(node) => node.checked_type_names(),
        }
    }

    fn decoded_through<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S, reading: ContextReading<'_>) -> Result<T, serde_json::Error> {
        match self {
            ContextNode::Aliased(node) => node.decoded_through(seed, reading),
            ContextNode::Contained(node) => node.decoded_through(seed, reading),
        }
    }

    fn geometry_limit(self) -> Option<GeometryPositionLimit> {
        match self {
            ContextNode::Aliased(node) => node.geometry_limit(),
            ContextNode::Contained(node) => node.geometry_limit(),
        }
    }

    fn redefines_core_terms(self) -> bool {
        match self {
            ContextNode::Aliased(node) => node.redefines_core_terms(),
            ContextNode::Contained(node) => node.redefines_core_terms(),
        }
    }

    fn key_terms(self) -> &'n ExpansionKeyTerms {
        match self {
            ContextNode::Aliased(node) => node.key_terms(),
            ContextNode::Contained(node) => node.key_terms(),
        }
    }
}
