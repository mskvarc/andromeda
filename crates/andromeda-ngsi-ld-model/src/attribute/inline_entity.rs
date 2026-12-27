//! The output-only inline entity payload carried by relationship members.

use crate::{
    attribute::{one_or_many::OneOrMany, structure_budget},
    entity::Entity,
    node_refusal::{NodeReadError, RefusedMember},
};
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeShape};

/// Output-only inline entity payload for `Relationship.entity`.
pub type InlineEntity = OneOrMany<Entity>;

/// The entities a clause 4.5.23 join wrote inline under the member `name`:
/// one entity or an array of them, each read as an entity is, so a Linked
/// Entity written concisely (clause 4.5.2.3) reads as one written normalized.
/// Where `node` is read against the entity value limit, each is an entity of its
/// own held to it. One certain to be past it refuses the entity it is in, and none
/// after it is read.
///
/// # Errors
///
/// Returns [`NodeReadError::Refused`] for a node that is no entity, or an
/// array holding one, located at `name`.
pub fn inline_entities<'n, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<InlineEntity, NodeReadError> {
    let within = |error: NodeReadError| error.within_member(&name.to_string());
    let linked = |node: N| {
        let (entity, standing) = structure_budget::apart(node, || <Entity>::from_node(node));
        structure_budget::carry(node, standing);
        entity
    };
    match node.shape() {
        NodeShape::Array(items) => items
            .into_iter()
            .enumerate()
            .take_while(|(_, item)| !structure_budget::is_spent(*item))
            .map(|(index, item)| linked(item).map_err(|error| within(error.within_element(index))))
            .collect::<Result<Vec<_>, _>>()
            .map(OneOrMany::Many),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => {
            linked(node).map(OneOrMany::One).map_err(within)
        }
    }
}
