//! The typed expanded value of a Property, a `ListProperty` item, or a member
//! of a structured value.
//!
//! JSON-LD expansion turns a scalar into a value object, a JSON object into a
//! node whose members are expanded names (see
//! [`crate::expanded_value_name`]), an array under a `@list` container
//! into a list object, and a value coerced to `@json` into a JSON literal. The
//! four are the variants here; nothing else can stand in a value position.
//!
//! Every structured value read back builds its nodes' member maps, so the
//! member names are hashed with foldhash, a fast hasher randomly seeded per
//! process. A map iterates in insertion order and compares regardless of
//! order, whatever its hasher.

use crate::{
    expanded_value_name::ExpandedValueName,
    literal::Literal,
    node_id::NodeId,
    value_mode::{Stored, ValueMode},
};
use andromeda_json_literal::JsonLiteral;
use foldhash::fast::RandomState;
use indexmap::IndexMap;

/// One expanded value.
#[derive(Clone, Debug, PartialEq)]
pub enum ExpandedValue<M: ValueMode = Stored> {
    /// A value object: one scalar with its datatype or language.
    Literal(Literal),
    /// A JSON literal (`"@type": "@json"`).
    Json(JsonLiteral),
    /// A node object or a node reference, held apart so the far more common
    /// scalars do not carry its size.
    Node(Box<ValueNode<M>>),
    /// A list object (`@list`), in order.
    List(Vec<ExpandedValue<M>>),
}

/// The members of a node by expanded name, in written order.
pub type ValueNodeMembers<M> = IndexMap<ExpandedValueName, <M as ValueMode>::Member, RandomState>;

/// A node of a structured value: what expansion makes of a JSON object.
///
/// A node holding only an identifier is a node reference.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueNode<M: ValueMode = Stored> {
    /// The node's `@id`.
    id: Option<NodeId>,
    /// The node's `@type` entries, in order.
    types: Vec<ExpandedValueName>,
    /// The node's members by expanded name, in written order.
    members: ValueNodeMembers<M>,
}

impl<M: ValueMode> ValueNode<M> {
    /// Assemble a node from its parts.
    #[must_use]
    pub const fn new(id: Option<NodeId>, types: Vec<ExpandedValueName>, members: ValueNodeMembers<M>) -> ValueNode<M> {
        ValueNode { id, types, members }
    }

    /// The node's `@id`, when it has one.
    #[must_use]
    pub const fn id(&self) -> Option<&NodeId> {
        self.id.as_ref()
    }

    /// The node's `@type` entries.
    #[must_use]
    pub fn types(&self) -> &[ExpandedValueName] {
        &self.types
    }

    /// The node's members by expanded name.
    #[must_use]
    pub const fn members(&self) -> &ValueNodeMembers<M> {
        &self.members
    }

    /// The node's members, for a mutation.
    pub const fn members_mut(&mut self) -> &mut ValueNodeMembers<M> {
        &mut self.members
    }

    /// Whether the node carries only an identifier.
    #[must_use]
    pub fn is_reference(&self) -> bool {
        self.id.is_some() && self.types.is_empty() && self.members.is_empty()
    }

    /// Give the node up as its parts.
    #[must_use]
    pub fn into_parts(self) -> (Option<NodeId>, Vec<ExpandedValueName>, ValueNodeMembers<M>) {
        (self.id, self.types, self.members)
    }
}

impl ValueNode<Stored> {
    /// The values of the member `name`, read by expanded name (the clause 4.9
    /// attribute path into a structured value).
    #[must_use]
    pub fn member(&self, name: &str) -> Option<&[ExpandedValue]> {
        self.members.get(name).map(Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        expanded_value::{ValueNode, ValueNodeMembers},
        expanded_value_name::ExpandedValueName,
        operation::speed_entity::number,
        value_mode::Stored,
    };
    use pretty_assertions::assert_eq;

    /// A node whose members `names` name, in that order, each holding one
    /// number.
    fn node(names: &[&str]) -> ValueNode {
        let members = names
            .iter()
            .zip(1..)
            .map(|(raw, value)| (raw.parse::<ExpandedValueName>().expect("a member name"), vec![number::<_>(value)]))
            .collect::<ValueNodeMembers<Stored>>();
        ValueNode::new(None, Vec::new(), members)
    }

    #[test]
    fn node_members_iterate_in_written_order() {
        let held = node(&["https://example.org/z", "https://example.org/a", "https://example.org/m"]);
        assert_eq!(
            held.members().keys().map(ExpandedValueName::as_str).collect::<Vec<_>>(),
            vec!["https://example.org/z", "https://example.org/a", "https://example.org/m"]
        );
        assert_eq!(held.member("https://example.org/a"), Some([number(2)].as_slice()));
    }

    /// Equality, like the names it compares, ignores the order written.
    #[test]
    fn nodes_with_the_same_members_compare_equal_in_any_order() {
        let forward = node(&["https://example.org/z", "https://example.org/a"]);
        let (_, _, members) = node(&["https://example.org/z", "https://example.org/a"]).into_parts();
        let backward = ValueNode::new(None, Vec::new(), members.into_iter().rev().collect());
        assert_eq!(forward, backward);
    }
}
