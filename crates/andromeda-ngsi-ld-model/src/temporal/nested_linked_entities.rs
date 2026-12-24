//! The Linked Entities a holder's `join=inline` nested in the instances of a
//! Temporal Evolution (clause 4.5.23, under `temporal_linked_retrieval`), which
//! the reading of the evolution leaves out.
//!
//! A holder is asked for the join so that it follows the Relationships of a `q`
//! (clause 5.7.4.4). The broker that asked walks the Linked Entities itself once
//! every holder has answered. A nested one is a Temporal Evolution too, whose
//! Scope is a reified Attribute (clause 4.5.6), so it doesn't read as the entity
//! a Core `join` nests in the same place.

use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, NodeMembers, NodeShape},
    concise_reading::{ObjectReading, read_object},
};
use andromeda_ngsi_ld_vocabulary::compact::properties as compact_properties;

/// `shape`, that of a node standing for one instance, without the Linked
/// Entities nested in it.
pub(super) fn left_out_of<'n, N: CompactNode<'n>>(shape: NodeShape<'n, Vec<N>, NodeMembers<'n, N>>) -> NodeShape<'n, Vec<N>, NodeMembers<'n, N>> {
    shape.map_children(
        |items| items,
        |members| match nesting_member(&members) {
            Some(nesting) => NodeMembers::new(members.into_iter().filter(|(name, _)| name != nesting).collect()),
            None => members,
        },
    )
}

/// The member of the object holding `members` that nests Linked Entities;
/// `None` when it has none. An instance of another family is prohibited one, and
/// is left for its reading to refuse.
fn nesting_member<'n, N: CompactNode<'n>>(members: &NodeMembers<'n, N>) -> Option<&'static str> {
    if !members.contains(compact_properties::ENTITY) && !members.contains(compact_properties::ENTITY_LIST) {
        return None;
    }
    match read_object(members).ok()? {
        ObjectReading::Instance(AttributeType::Relationship) => Some(compact_properties::ENTITY),
        ObjectReading::Instance(AttributeType::ListRelationship) => Some(compact_properties::ENTITY_LIST),
        ObjectReading::Instance(
            AttributeType::Property
            | AttributeType::GeoProperty
            | AttributeType::LanguageProperty
            | AttributeType::VocabProperty
            | AttributeType::JsonProperty
            | AttributeType::ListProperty,
        )
        | ObjectReading::GeoPropertyValue
        | ObjectReading::PropertyValue => None,
    }
}
