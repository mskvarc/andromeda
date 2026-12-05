//! A compact node whose reserved members are read under their core names.
//!
//! A document written under a context that defines another term for a
//! reserved NGSI-LD member writes the member under that term. The node applies
//! [`CoreTermAliases`] while it is walked: each member name is read as the core
//! term it stands for, and so is each string of a `type` member. A typed member
//! whose objects hold core terms is decoded through the same aliases. A value
//! is never renamed inside: what a node holds as JSON is taken from the node as
//! it was written. A member written under a term that redefines its core term
//! is handed up under the core name, marked with the term.
//!
//! Every node read through a context is read through this layer, so it also
//! answers which terms of that context JSON-LD expansion reads otherwise than
//! as a term ([`ExpansionKeyTerms`]), for a reader to ask what expansion makes
//! of a member written under one.

use crate::{
    compact_node::{CompactNode, NodeKind, NodeShape, WalkedChildren, compact_member_name::CompactMemberName, context_reading::ContextReading},
    core_term_aliases::{CoreTermAliases, Standing},
    expansion_key_terms::ExpansionKeyTerms,
    value_budget::ValueBudget,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, uri::Uri};
use serde::de::DeserializeSeed;

/// A compact node whose members are read under the core terms their names
/// alias.
#[derive(Debug, Clone, Copy)]
pub struct AliasedNode<'a, N> {
    /// The node as written.
    node: N,
    /// The aliases its members are read through.
    aliases: &'a CoreTermAliases,
    /// The terms of its context that expansion reads otherwise than as a
    /// term.
    keys: &'a ExpansionKeyTerms,
    /// What the node stands for.
    standing: Standing,
}

impl<'a, N> AliasedNode<'a, N> {
    /// Read `node` through `aliases`, under a context whose terms that
    /// expansion reads otherwise than as a term are `keys`.
    #[must_use]
    pub const fn new(node: N, aliases: &'a CoreTermAliases, keys: &'a ExpansionKeyTerms) -> AliasedNode<'a, N> {
        AliasedNode {
            node,
            aliases,
            keys,
            standing: Standing::Node,
        }
    }
}

/// The elements of an array read through aliases, each standing where the
/// array stands.
#[derive(Debug)]
pub struct AliasedElements<'a, I> {
    /// The elements as written.
    items: I,
    /// The aliases they are read through.
    aliases: &'a CoreTermAliases,
    /// The terms of their context that expansion reads otherwise than as a
    /// term.
    keys: &'a ExpansionKeyTerms,
    /// What the array, and so each of its elements, stands for.
    standing: Standing,
}

impl<'a, N, I: Iterator<Item = N>> Iterator for AliasedElements<'a, I> {
    type Item = AliasedNode<'a, N>;

    fn next(&mut self) -> Option<AliasedNode<'a, N>> {
        let (aliases, keys, standing) = (self.aliases, self.keys, self.standing);
        self.items.next().map(|node| AliasedNode { node, aliases, keys, standing })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl<N, I: WalkedChildren<Item = N>> WalkedChildren for AliasedElements<'_, I> {
    fn reservation(&self) -> usize {
        self.items.reservation()
    }
}

/// The members of an object read through aliases, each under the core term
/// its name stands for.
#[derive(Debug)]
pub struct AliasedMembers<'a, I> {
    /// The members as written.
    members: I,
    /// The aliases their names are read through.
    aliases: &'a CoreTermAliases,
    /// The terms of their context that expansion reads otherwise than as a
    /// term.
    keys: &'a ExpansionKeyTerms,
}

impl<'a: 'n, 'n, N, I: Iterator<Item = (CompactMemberName<'n>, N)>> Iterator for AliasedMembers<'a, I> {
    type Item = (CompactMemberName<'n>, AliasedNode<'a, N>);

    fn next(&mut self) -> Option<(CompactMemberName<'n>, AliasedNode<'a, N>)> {
        let (name, node) = self.members.next()?;
        let name = self.aliases.member_name(name);
        let standing = Standing::of_member(&name);
        Some((
            name,
            AliasedNode {
                node,
                aliases: self.aliases,
                keys: self.keys,
                standing,
            },
        ))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.members.size_hint()
    }
}

impl<'a: 'n, 'n, N, I: WalkedChildren<Item = (CompactMemberName<'n>, N)>> WalkedChildren for AliasedMembers<'a, I> {
    fn reservation(&self) -> usize {
        self.members.reservation()
    }
}

impl<'a: 'n, 'n, N: CompactNode<'n>> CompactNode<'n> for AliasedNode<'a, N> {
    type Elements = AliasedElements<'a, N::Elements>;
    type Members = AliasedMembers<'a, N::Members>;

    fn walk(self) -> NodeShape<'n, AliasedElements<'a, N::Elements>, AliasedMembers<'a, N::Members>> {
        let (aliases, keys, standing) = (self.aliases, self.keys, self.standing);
        match self.node.walk() {
            NodeShape::String(text) => NodeShape::String(aliases.string(text, standing)),
            shape @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Array(_) | NodeShape::Object(_) | NodeShape::Geometry(_)) => {
                shape.map_children(
                    |items| AliasedElements {
                        items,
                        aliases,
                        keys,
                        standing,
                    },
                    |members| AliasedMembers { members, aliases, keys },
                )
            }
        }
    }

    fn literal(self) -> Result<JsonLiteral, JsonLiteralError> {
        self.node.literal()
    }

    fn decoded_by<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<T, serde_json::Error> {
        self.node.decoded_by(seed)
    }

    fn is_null(self) -> bool {
        self.node.is_null()
    }

    fn node_kind(self) -> NodeKind {
        self.node.node_kind()
    }

    fn value_budget(self) -> Option<&'n ValueBudget> {
        self.node.value_budget()
    }

    // The URI is what the node decodes as, and a node decodes as the node
    // below it does, aliases left aside.
    fn stored_uri(self) -> Option<&'n Uri> {
        self.node.stored_uri()
    }

    // The names are what the node decodes as, and a node decodes as the node
    // below it does, aliases left aside.
    fn checked_type_name(self) -> Option<&'n EntityTypeName> {
        self.node.checked_type_name()
    }

    fn checked_type_names(self) -> Option<Vec<EntityTypeName>> {
        self.node.checked_type_names()
    }

    fn decoded_through<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S, reading: ContextReading<'_>) -> Result<T, serde_json::Error> {
        self.node.decoded_through(seed, reading.with_aliases(self.aliases))
    }

    fn geometry_limit(self) -> Option<GeometryPositionLimit> {
        self.node.geometry_limit()
    }

    fn redefines_core_terms(self) -> bool {
        self.aliases.redefines_core_terms()
    }

    fn key_terms(self) -> &'n ExpansionKeyTerms {
        self.keys
    }
}
