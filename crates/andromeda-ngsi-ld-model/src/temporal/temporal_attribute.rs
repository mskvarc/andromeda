//! The instances one attribute holds in a Temporal Evolution of an Entity
//! (ETSI GS CIM 009 clause 4.5.7).
//!
//! A temporal representation gives each attribute the sequence of instances it
//! took over time, several of them possibly sharing one `datasetId`, each
//! carrying its own `instanceId` and the Temporal Properties that place it. A
//! deletion is one more instance: its family's deletion encoding in the value
//! member beside a `deletedAt` (clause 4.5.0), so it is read and written like
//! any other instance.

use crate::{
    attribute::instance::{Attribute, AttributeValue},
    node_refusal::{NodeReadError, NodeRefusal},
    temporal::{nested_linked_entities::left_out_of, simplified_unfold::instances_of},
};
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeShape};
use andromeda_ngsi_ld_vocabulary::compact::properties as compact_properties;

/// The instances of one attribute of a temporal entity, in the order the
/// representation lists them, and the family they belong to.
///
/// The family is the one of the first instance; it is kept apart so an
/// attribute a clause 6.3.10 page cut left without any instance can still name
/// its `type` and its plural member in the simplified representation (clause
/// 4.5.9). An empty array names neither, so the family of an attribute another
/// holder answered with one is not known.
#[derive(Clone, Debug)]
pub struct TemporalAttribute {
    /// The family the attribute's instances belong to; `None` where the
    /// attribute was read without one.
    family: Option<AttributeType>,
    /// The instances; none only for an attribute the page cut emptied.
    instances: Vec<Attribute>,
}

impl TemporalAttribute {
    /// An attribute whose instances were all left beyond a page cut, of the
    /// family they recorded, when it is known.
    #[must_use]
    pub const fn emptied(family: Option<AttributeType>) -> TemporalAttribute {
        TemporalAttribute { family, instances: Vec::new() }
    }

    /// The attribute holding `instances`, of the family of the first one.
    #[must_use]
    pub fn observed(instances: Vec<Attribute>) -> TemporalAttribute {
        TemporalAttribute {
            family: instances.first().map(Attribute::attribute_type),
            instances,
        }
    }

    /// The family the attribute's instances belong to; `None` where the
    /// attribute was read without one.
    #[must_use]
    pub const fn family(&self) -> Option<AttributeType> {
        self.family
    }

    /// The instances, in order.
    #[must_use]
    pub fn instances(&self) -> &[Attribute] {
        &self.instances
    }

    /// The instances, for a mutation.
    pub const fn instances_mut(&mut self) -> &mut Vec<Attribute> {
        &mut self.instances
    }

    /// Give the instances up.
    #[must_use]
    pub fn into_instances(self) -> Vec<Attribute> {
        self.instances
    }

    /// The instances as the multi-attribute member the compact model writes.
    #[must_use]
    pub fn into_member(self) -> AttributeValue {
        AttributeValue::Multiple(self.instances)
    }

    /// The attribute a compact node written under `name` is: one instance
    /// object, or an array of them, each object in the clause 4.5.9
    /// simplified representation unfolded into the instances its pairs stand
    /// for. An empty array names the attribute and neither an instance nor a
    /// family: a peer writes one whose instances all lie past the cut of its
    /// page (clause 6.3.10). The Linked Entities a holder's join nested in an
    /// instance (clause 4.5.23) are left out.
    ///
    /// # Errors
    ///
    /// Returns the refusal of the first element that is neither an instance of
    /// any family nor a simplified attribute object, located at the element.
    pub fn from_node<'n, N: CompactNode<'n>>(name: &str, node: N) -> Result<TemporalAttribute, NodeReadError> {
        Ok(TemporalAttribute::observed(instances_of(name, node, left_out_of)?.0))
    }

    /// The reified Scope history (clause 4.5.6) a compact object holds as its
    /// `scope` member, `None` when it holds no event of one. It is the one
    /// member read: the object need name neither an `id` nor a `type`.
    ///
    /// # Errors
    ///
    /// Returns [`NodeRefusal::NotAnObject`] for a node that is no object, and
    /// as [`TemporalAttribute::from_node`], located at `scope`.
    pub fn scope_history_of<'n, N: CompactNode<'n>>(node: N) -> Result<Option<TemporalAttribute>, NodeReadError> {
        let NodeShape::Object(members) = node.shape() else {
            return Err(NodeRefusal::NotAnObject.into());
        };
        match members.get(compact_properties::SCOPE) {
            Some(history) => TemporalAttribute::scope_history_from(history).map_err(|error| error.within_member(compact_properties::SCOPE)),
            None => Ok(None),
        }
    }

    /// The Scope history the `scope` member `node` is; `None` when it lists no
    /// event. A page carries the Scope history whole (clause 4.18), so an empty
    /// one stands for no Scope past a cut.
    ///
    /// # Errors
    ///
    /// As [`TemporalAttribute::from_node`].
    pub(crate) fn scope_history_from<'n, N: CompactNode<'n>>(node: N) -> Result<Option<TemporalAttribute>, NodeReadError> {
        let history = TemporalAttribute::from_node(compact_properties::SCOPE, node)?;
        Ok((!history.instances.is_empty()).then_some(history))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute::instance::Attribute,
        node_refusal::{NodeReadError, NodeRefusal, RefusedNode},
        temporal::temporal_attribute::TemporalAttribute,
    };
    use andromeda_json_literal::raw_json::RawJson;
    use sonic_rs::{Value, json};

    /// The Scope history of the object `body`, or the node the read refused.
    fn history_of(body: &Value) -> Result<Option<TemporalAttribute>, RefusedNode> {
        let raw = RawJson::validated(body.to_string()).expect("raw JSON");
        match TemporalAttribute::scope_history_of(raw.piece()) {
            Ok(history) => Ok(history),
            Err(NodeReadError::Refused(refused)) => Err(refused),
        }
    }

    /// Clause 4.5.6: both instances of a reified Scope are read, with their
    /// temporal members, from an object naming no `id` or `type`.
    #[test]
    fn a_reified_scope_is_read_from_an_object_naming_no_entity() {
        let history = history_of(&json!({
            "scope": [
                {"type": "Property", "value": "/Madrid", "createdAt": "2025-01-01T00:00:01Z"},
                {"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": "2025-01-02T00:00:00Z"}
            ],
            "speed": [{"type": "Property", "value": 1}]
        }))
        .expect("the object reads")
        .expect("it holds a Scope history");
        pretty_assertions::assert_eq!(history.instances().len(), 2);
    }

    /// The JSON each instance of the Scope history of the object `body` holds
    /// as its value.
    fn history_values(body: &Value) -> Vec<String> {
        history_of(body)
            .expect("the object reads")
            .expect("it holds a Scope history")
            .instances()
            .iter()
            .map(|instance| match instance {
                Attribute::Property(property) => property.value.read().expect("a read value").literal().text().to_owned(),
                other @ (Attribute::Relationship(_)
                | Attribute::VocabProperty(_)
                | Attribute::GeoProperty(_)
                | Attribute::LanguageProperty(_)
                | Attribute::JsonProperty(_)
                | Attribute::ListProperty(_)
                | Attribute::ListRelationship(_)) => panic!("a Property: {other:?}"),
            })
            .collect()
    }

    /// Clause 4.5.6 with Table 5.2.4-1: each value of the Scope history is the
    /// Scope or the Scopes in force, String or String[], so a string written as
    /// a value object, as a client may under a default `@language` or
    /// `@direction` (JSON-LD 1.1 API section 6.3.2), is held as the bare string,
    /// in the normalized and the simplified temporal representations alike, the
    /// Null of a deleted Scope included.
    #[test]
    fn the_scope_history_holds_each_scope_as_the_bare_string() {
        let normalized = history_values(&json!({
            "scope": [
                {"type": "Property", "value": {"@value": "/Madrid"}, "createdAt": "2025-01-01T00:00:01Z"},
                {"type": "Property", "value": {"@value": "/Fleet", "@language": "fr"}, "createdAt": "2025-01-01T00:00:02Z"},
                {"type": "Property", "value": "/Bare", "createdAt": "2025-01-01T00:00:03Z"},
                {"type": "Property", "value": [{"@value": "/A"}, "/B", {"@value": "/C", "@direction": "rtl"}], "createdAt": "2025-01-01T00:00:04Z"},
                {"type": "Property", "value": {"@value": "urn:ngsi-ld:null"}, "deletedAt": "2025-01-02T00:00:00Z"}
            ]
        }));
        pretty_assertions::assert_eq!(
            normalized,
            [r#""/Madrid""#, r#""/Fleet""#, r#""/Bare""#, r#"["/A","/B","/C"]"#, r#""urn:ngsi-ld:null""#]
        );
        let simplified = history_values(&json!({
            "scope": {"type": "Property", "values": [
                [{"@value": "/Madrid", "@direction": "rtl"}, "2025-01-01T00:00:01Z"],
                [[{"@value": "/A"}, {"@value": "/B"}], "2025-01-01T00:00:02Z"]
            ]}
        }));
        pretty_assertions::assert_eq!(simplified, [r#""/Madrid""#, r#"["/A","/B"]"#]);
    }

    /// The value of an Attribute other than the Scope history is data, which
    /// keeps the value object it is written as (clause 4.6.4).
    #[test]
    fn the_value_of_an_attribute_keeps_its_value_object() {
        let raw = RawJson::validated(json!([{"type": "Property", "value": {"@value": "/Madrid"}}]).to_string()).expect("raw JSON");
        let attribute = TemporalAttribute::from_node("speed", raw.piece()).expect("the attribute reads");
        let [Attribute::Property(property)] = attribute.instances() else {
            panic!("one Property: {attribute:?}");
        };
        pretty_assertions::assert_eq!(property.value.read().expect("a read value").literal().text(), r#"{"@value":"/Madrid"}"#);
    }

    #[test]
    fn an_object_without_a_scope_member_holds_no_history() {
        assert!(
            history_of(&json!({"speed": [{"type": "Property", "value": 1}]}))
                .expect("the object reads")
                .is_none()
        );
    }

    #[test]
    fn a_node_that_is_no_object_is_refused() {
        let refused = history_of(&json!([1])).expect_err("an array is no entity");
        assert!(matches!(refused.refusal, NodeRefusal::NotAnObject), "{refused:?}");
    }

    /// An instance no family admits is refused at the `scope` member.
    #[test]
    fn an_instance_of_no_family_is_refused_at_the_scope_member() {
        let refused = history_of(&json!({"scope": [{"type": "Nothing"}]})).expect_err("the instance is refused");
        pretty_assertions::assert_eq!(refused.path.to_string(), "/scope/0", "{refused:?}");
    }

    /// The instances of the attribute `room` a holder answered as `member`.
    fn answered(member: &Value) -> Vec<Attribute> {
        let raw = RawJson::validated(member.to_string()).expect("raw JSON");
        match TemporalAttribute::from_node("room", raw.piece()) {
            Ok(attribute) => attribute.into_instances(),
            Err(error) => panic!("the attribute reads: {error:?}"),
        }
    }

    /// Clause 4.5.23 under `temporal_linked_retrieval`: a holder nests the
    /// Temporal Evolution of the entity an instance names, whose Scope is a
    /// history (clause 4.5.6), and the instance is read without it.
    #[test]
    fn a_linked_evolution_nested_in_an_instance_is_left_out() {
        let nested = json!({
            "id": "urn:ngsi-ld:Room:1",
            "type": "Room",
            "scope": [{"type": "Property", "value": "/Madrid", "observedAt": "2020-01-01T00:00:00Z"}],
            "level": [
                {"type": "Property", "value": 9, "observedAt": "2020-01-01T00:00:00Z"},
                {"type": "Property", "value": 8, "observedAt": "2020-01-02T00:00:00Z"}
            ]
        });
        let one = json!({"type": "Relationship", "object": "urn:ngsi-ld:Room:1", "observedAt": "2020-01-01T00:00:00Z", "entity": nested});
        let list = json!({"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Room:1"}], "entityList": [nested]});
        let read = [answered(&one), answered(&json!([one.clone(), one])), answered(&json!([list]))].concat();
        pretty_assertions::assert_eq!(read.len(), 4);
        for instance in read {
            match instance {
                Attribute::Relationship(relationship) => assert!(relationship.entity.is_none() && relationship.common.sub_attributes.is_empty()),
                Attribute::ListRelationship(list) => assert!(list.entity_list.is_none() && list.common.sub_attributes.is_empty()),
                other @ (Attribute::Property(_)
                | Attribute::VocabProperty(_)
                | Attribute::GeoProperty(_)
                | Attribute::LanguageProperty(_)
                | Attribute::JsonProperty(_)
                | Attribute::ListProperty(_)) => panic!("a Relationship: {other:?}"),
            }
        }
    }

    /// Table 5.2.6-1 gives `entity` to a Relationship alone, so a Property that
    /// holds one is refused and not read without it.
    #[test]
    fn a_property_nesting_a_linked_entity_is_refused() {
        let property = json!([{"type": "Property", "value": 1, "entity": {"id": "urn:ngsi-ld:Room:1", "type": "Room"}}]);
        let raw = RawJson::validated(property.to_string()).expect("raw JSON");
        assert!(TemporalAttribute::from_node("room", raw.piece()).is_err());
    }
}
