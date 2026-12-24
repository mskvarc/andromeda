//! Where a `q` hop reads the entities a Relationship links to (clause 4.9).
//!
//! The `LinkedEntityRelation` production, written `rel{…}`, "makes a sub-query
//! on matching target objects" (clause 4.9 EXAMPLE 13): the entities the
//! Relationship's objects name, which the entity under evaluation does not
//! hold. Whoever evaluates a filter in memory therefore hands the evaluator a
//! source of those entities beside the entity itself.

use crate::queried_entity::{
    attribute_reading::{QueriedEntity, QueriedInstance, QueriedValueNode, ValuePresence},
    queried_geometry::NoGeometry,
    value_item::ValueItem,
};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, attribute_name::AttributeName, attribute_type::AttributeType, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_query::filter::{instance_metadata::InstanceMetadata, language_matching::LanguageMatching, target_language::LanguageSelector};
use std::{
    borrow::Cow,
    iter::{Empty, empty},
};

/// The entities a hop may cross into, looked up by the Relationship object
/// naming them.
pub trait LinkedEntities<'a>: Copy {
    /// One linked entity, read the way the evaluator reads any entity.
    type Entity: QueriedEntity<'a>;

    /// The entity `object` names, `declaration` being what the Relationship
    /// naming it says of it, or `None` when the source holds no entity by that
    /// identifier or the declaration keeps the hop from it: a hop then reaches
    /// nothing through that object.
    fn linked(self, object: &str, declaration: TargetDeclaration) -> Option<Self::Entity>;
}

/// What a Relationship says of the entities it names (clause 4.5.23.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetDeclaration {
    /// Its `objectType` declares each an Internal Linked Entity, which a
    /// context source may hold.
    Internal,
    /// It carries no `objectType`: only an entity stored here is retrievable
    /// through it.
    Undeclared,
}

/// A source holding no linked entity, for an evaluation whose hops are
/// answered elsewhere or cannot occur.
///
/// A store compiles every hop of a query's `q` itself, and the Context Source
/// Properties a `csf` reads carry no Relationship; an in-memory evaluation of
/// either reaches nothing through a hop.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoLinkedEntities;

/// The entity a [`NoLinkedEntities`] source never yields, uninhabited.
#[derive(Clone, Copy, Debug)]
pub enum NoLinkedEntity {}

impl LinkedEntities<'_> for NoLinkedEntities {
    type Entity = NoLinkedEntity;

    fn linked(self, _object: &str, _declaration: TargetDeclaration) -> Option<NoLinkedEntity> {
        None
    }
}

impl<'a> QueriedEntity<'a> for NoLinkedEntity {
    type Instance = NoLinkedEntity;

    fn attribute_instances(self, _attribute: &AttributeIri) -> impl Iterator<Item = NoLinkedEntity> {
        empty()
    }

    fn types(self) -> impl Iterator<Item = &'a EntityTypeName> {
        empty()
    }
}

impl<'a> QueriedInstance<'a> for NoLinkedEntity {
    type Node = NoLinkedEntity;
    type Geometry = NoGeometry;

    fn family(self) -> AttributeType {
        match self {}
    }

    fn values(self) -> impl Iterator<Item = ValueItem<'a, NoLinkedEntity>> {
        empty()
    }

    fn geometry(self) -> Option<NoGeometry> {
        match self {}
    }

    fn value_presence(self) -> ValuePresence {
        match self {}
    }

    fn language_values(self, _wanted: LanguageSelector<'_>, _matching: LanguageMatching) -> impl Iterator<Item = ValueItem<'a, NoLinkedEntity>> {
        empty()
    }

    fn sub_attribute_instances(self, _name: &AttributeName) -> impl Iterator<Item = NoLinkedEntity> {
        empty()
    }

    fn metadata(self, _member: InstanceMetadata) -> impl Iterator<Item = Cow<'a, str>> {
        empty()
    }
}

impl<'a> QueriedValueNode<'a> for NoLinkedEntity {
    fn id(self) -> Option<&'a str> {
        match self {}
    }

    // The type has no value, so no node of it holds a member.
    fn member_values(self, _member: &AttributeName) -> Option<impl Iterator<Item = ValueItem<'a, NoLinkedEntity>>> {
        None::<Empty<ValueItem<'a, NoLinkedEntity>>>
    }
}

#[cfg(test)]
mod tests {
    use crate::queried_entity::linked_entities::{LinkedEntities, NoLinkedEntities, TargetDeclaration};

    #[test]
    fn a_source_holding_no_linked_entity_links_nothing() {
        assert!(NoLinkedEntities.linked("urn:ngsi-ld:Parking:1", TargetDeclaration::Internal).is_none());
    }
}
