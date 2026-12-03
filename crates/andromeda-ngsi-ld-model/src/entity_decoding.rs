//! Decoding an [`Entity`] and an [`EntityPatch`] from any serde deserializer.
//!
//! The entity is written as the JSON text the deserializer delivers, admitted,
//! and read in place by the compact model's one reading of a node
//! ([`Entity::from_node`]), so an entity decoded this way is exactly what the
//! same entity of a request or a compacted document reads as. Nothing builds a
//! JSON tree on the way.

use crate::{
    attribute::{member_decoding::refusal, member_reading::MemberReading},
    entity::{Entity, EntityPatch},
};
use andromeda_json_literal::JsonLiteral;
use serde::{Deserialize, Deserializer};

// Hand-written: the entity is read by the compact model's reading of a node,
// which no derive expresses.
impl<'de, M: MemberReading> Deserialize<'de> for Entity<M> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Entity<M>, D::Error> {
        let literal = JsonLiteral::deserialize(deserializer)?;
        Entity::<M>::from_node(literal.piece()).map_err(refusal)
    }
}

// Hand-written for the same reason as the entity's decoding.
impl<'de, M: MemberReading> Deserialize<'de> for EntityPatch<M> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<EntityPatch<M>, D::Error> {
        let literal = JsonLiteral::deserialize(deserializer)?;
        EntityPatch::<M>::from_node(literal.piece()).map_err(refusal)
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::Entity;
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use pretty_assertions::assert_eq;

    /// The members of an Entity are read in the order written, its
    /// Attributes and each Attribute's sub-attributes alike, whatever the
    /// hasher of the maps that hold them.
    #[test]
    fn attributes_and_sub_attributes_keep_their_written_order() {
        let entity: Entity = serde_json::from_str(
            r#"{"id": "urn:ngsi-ld:T:1", "type": "T",
                "zeta": {"type": "Property", "value": 1, "zz": {"type": "Property", "value": 1}, "aa": {"type": "Property", "value": 2}},
                "alpha": {"type": "Property", "value": 2},
                "mu": {"type": "Property", "value": 3}}"#,
        )
        .expect("an Entity");
        assert_eq!(entity.attrs.keys().map(AttributeName::as_str).collect::<Vec<_>>(), vec!["zeta", "alpha", "mu"]);
        let sub_attributes = entity
            .attrs
            .get("zeta")
            .and_then(|value| value.instances().next())
            .map(|attribute| attribute.common().sub_attributes.keys().map(ToString::to_string).collect::<Vec<_>>());
        assert_eq!(sub_attributes, Some(vec!["zz".to_owned(), "aa".to_owned()]));
    }
}
