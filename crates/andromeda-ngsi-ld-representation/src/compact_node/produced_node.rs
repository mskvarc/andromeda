//! A compact node a Context Producer wrote, read without the members it may
//! not supply.
//!
//! Clause 5.2.2 makes `createdAt`, `modifiedAt` and `deletedAt` system
//! generated: "They shall not be provided by Context Producers. In the event
//! that they are provided ... implementations shall ignore them". Clause 5.2.5
//! and its siblings make the `previous...` member of a family read-only in the
//! same way. A request is therefore read as if it never named them, on the
//! entity and on every attribute instance alike, whatever they hold; a value is
//! never filtered inside, since what a node holds as JSON is taken from the
//! node as written.

use crate::{
    compact_node::{CompactNode, NodeKind, NodeShape, WalkedChildren, compact_member_name::CompactMemberName, context_reading::ContextReading},
    expansion_key_terms::ExpansionKeyTerms,
    value_budget::ValueBudget,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, entity_type_name::EntityTypeName, uri::Uri};
use andromeda_ngsi_ld_vocabulary::compact::properties as compact_properties;
use serde::de::DeserializeSeed;

/// The members clause 5.2.2 has the broker generate.
const SYSTEM_GENERATED: [&str; 3] = [compact_properties::CREATED_AT, compact_properties::MODIFIED_AT, compact_properties::DELETED_AT];

/// Whether a `deletedAt` a node names is read.
///
/// A Temporal Evolution a client writes records a deleted instance as the
/// instance whose value is the NGSI-LD Null "and the deletedAt Temporal
/// Property set" (clauses 4.5.7 and 5.5.4), so the write of one is the one
/// place a producer's `deletedAt` is data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeletedAt {
    /// The member is ignored, as clause 5.2.2 has every implementation do.
    Ignored,
    /// The member is read as written.
    Read,
}

/// Whether the member `name` is one the broker generates and a Context
/// Producer may not supply: a clause 5.2.2 system time, or the `previous...`
/// member of a family, which clause 5.2.5 and its siblings make read-only and
/// leave for the broker to report.
fn is_broker_generated(name: &str, deleted_at: DeletedAt) -> bool {
    let generated = match deleted_at {
        DeletedAt::Ignored => SYSTEM_GENERATED.contains(&name),
        DeletedAt::Read => name == compact_properties::CREATED_AT || name == compact_properties::MODIFIED_AT,
    };
    generated || AttributeType::ALL.iter().any(|family| family.previous_key() == name)
}

/// A compact node a Context Producer wrote.
#[derive(Debug, Clone, Copy)]
pub struct ProducedNode<N> {
    /// The node as written.
    node: N,
    /// Whether a `deletedAt` is read.
    deleted_at: DeletedAt,
}

impl<N> ProducedNode<N> {
    /// Read `node` as a Context Producer's.
    #[must_use]
    pub const fn new(node: N) -> ProducedNode<N> {
        ProducedNode {
            node,
            deleted_at: DeletedAt::Ignored,
        }
    }

    /// Read `node` as a Context Producer's Temporal Evolution, whose deleted
    /// instances carry their `deletedAt`.
    #[must_use]
    pub const fn recording_deletions(node: N) -> ProducedNode<N> {
        ProducedNode {
            node,
            deleted_at: DeletedAt::Read,
        }
    }
}

/// The elements of an array a Context Producer wrote, each read as the
/// producer's.
#[derive(Debug)]
pub struct ProducedElements<I> {
    /// The elements as written.
    items: I,
    /// Whether a `deletedAt` is read.
    deleted_at: DeletedAt,
}

impl<N, I: Iterator<Item = N>> Iterator for ProducedElements<I> {
    type Item = ProducedNode<N>;

    fn next(&mut self) -> Option<ProducedNode<N>> {
        let deleted_at = self.deleted_at;
        self.items.next().map(|node| ProducedNode { node, deleted_at })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl<N, I: WalkedChildren<Item = N>> WalkedChildren for ProducedElements<I> {
    fn reservation(&self) -> usize {
        self.items.reservation()
    }
}

/// The members of an object a Context Producer wrote, those the broker
/// generates passed over, each read as the producer's.
#[derive(Debug)]
pub struct ProducedMembers<I> {
    /// The members as written.
    members: I,
    /// Whether a `deletedAt` is read.
    deleted_at: DeletedAt,
}

impl<'n, N, I: Iterator<Item = (CompactMemberName<'n>, N)>> Iterator for ProducedMembers<I> {
    type Item = (CompactMemberName<'n>, ProducedNode<N>);

    fn next(&mut self) -> Option<(CompactMemberName<'n>, ProducedNode<N>)> {
        let deleted_at = self.deleted_at;
        self.members
            .find(|(name, _)| !is_broker_generated(name, deleted_at))
            .map(|(name, node)| (name, ProducedNode { node, deleted_at }))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.members.size_hint().1)
    }
}

impl<'n, N, I: WalkedChildren<Item = (CompactMemberName<'n>, N)>> WalkedChildren for ProducedMembers<I> {
    fn reservation(&self) -> usize {
        self.members.reservation()
    }
}

impl<'n, N: CompactNode<'n>> CompactNode<'n> for ProducedNode<N> {
    type Elements = ProducedElements<N::Elements>;
    type Members = ProducedMembers<N::Members>;

    fn walk(self) -> NodeShape<'n, ProducedElements<N::Elements>, ProducedMembers<N::Members>> {
        let deleted_at = self.deleted_at;
        self.node.walk().map_children(
            |items| ProducedElements { items, deleted_at },
            |members| ProducedMembers { members, deleted_at },
        )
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

    fn stored_uri(self) -> Option<&'n Uri> {
        self.node.stored_uri()
    }

    fn checked_type_name(self) -> Option<&'n EntityTypeName> {
        self.node.checked_type_name()
    }

    fn checked_type_names(self) -> Option<Vec<EntityTypeName>> {
        self.node.checked_type_names()
    }

    fn decoded_through<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S, reading: ContextReading<'_>) -> Result<T, serde_json::Error> {
        self.node.decoded_through(seed, reading)
    }

    fn geometry_limit(self) -> Option<GeometryPositionLimit> {
        self.node.geometry_limit()
    }

    fn redefines_core_terms(self) -> bool {
        self.node.redefines_core_terms()
    }

    fn key_terms(self) -> &'n ExpansionKeyTerms {
        self.node.key_terms()
    }
}
