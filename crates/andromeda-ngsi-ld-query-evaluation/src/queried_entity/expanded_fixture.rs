//! A test entity model read off expanded JSON-LD fixtures, implementing the
//! entity traits the evaluators read.
//!
//! The evaluator tests are written against the expanded documents a stored
//! entity and a notification payload carry. Decoding a fixture once into this
//! owned model, shaped the way a typed entity is (one family per instance,
//! instance members held as data, sub-attributes keyed by name), lets the same
//! fixtures drive the trait-based evaluators.

use crate::{
    q::target_value::TargetValue,
    queried_entity::{
        attribute_reading::{QueriedEntity, QueriedInstance, QueriedValueNode, ValuePresence},
        fixture_geometry::{FixtureGeometry, geometry_of},
        fixture_literal::FixtureLiteral,
        linked_entities::{LinkedEntities, TargetDeclaration},
        raw_json::RawJson,
        value_item::ValueItem,
    },
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, attribute_name::AttributeName, attribute_type::AttributeType, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::filter::{instance_metadata::InstanceMetadata, language_matching::LanguageMatching, target_language::LanguageSelector};
use andromeda_ngsi_ld_vocabulary::expanded::properties::OBJECT;
use endonym::tag::LanguageTag;
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Object, Value, ValueRef};
use std::{borrow::Cow, str::FromStr};
use strum::IntoEnumIterator;

/// The families in the order an expanded instance is searched for a value
/// member.
const FAMILY_SEARCH_ORDER: [AttributeType; 7] = [
    AttributeType::Property,
    AttributeType::Relationship,
    AttributeType::VocabProperty,
    AttributeType::LanguageProperty,
    AttributeType::JsonProperty,
    AttributeType::ListProperty,
    AttributeType::ListRelationship,
];

/// An entity decoded from an expanded fixture.
#[derive(Debug)]
pub(crate) struct FixtureEntity {
    /// The entity's `@id`.
    id: Option<String>,
    /// The entity's expanded types.
    types: Vec<EntityTypeName>,
    /// Every attribute with its instances, in fixture order.
    attributes: Vec<(AttributeName, Vec<FixtureInstance>)>,
}

/// An attribute instance decoded from an expanded fixture.
#[derive(Debug)]
pub(crate) struct FixtureInstance {
    /// The family, told by the value member the instance carries.
    family: AttributeType,
    /// The values of the family's value member.
    values: Vec<FixtureItem>,
    /// Whether the instance carries the family's value member.
    presence: ValuePresence,
    /// The instance members held as data, each with every node it holds.
    metadata: Vec<(InstanceMetadata, String)>,
    /// The sub-attributes with their instances.
    sub_attributes: Vec<(AttributeName, Vec<FixtureInstance>)>,
}

/// One value decoded from an expanded fixture.
#[derive(Debug)]
pub(crate) enum FixtureItem {
    /// A literal.
    Literal(FixtureLiteral),
    /// Raw JSON.
    Json(JsonLiteral),
    /// An IRI reference.
    Reference(String),
    /// A node with IRI-keyed members.
    Node(FixtureNode),
    /// A `GeoProperty` geometry.
    Geometry(FixtureGeometry),
    /// A nested list.
    Opaque,
}

/// A node of a structured value decoded from an expanded fixture.
#[derive(Debug)]
pub(crate) struct FixtureNode {
    /// The node's `@id`.
    id: Option<String>,
    /// The node's members with their values.
    members: Vec<(AttributeName, Vec<FixtureItem>)>,
}

impl FixtureEntity {
    /// Decode an expanded entity object or its one-element array document.
    pub(crate) fn from_expanded(document: &Value) -> FixtureEntity {
        let node = match document.as_ref() {
            ValueRef::Array(nodes) => nodes.first().expect("a one-element expanded document"),
            ValueRef::Null | ValueRef::Bool(_) | ValueRef::Number(_) | ValueRef::String(_) | ValueRef::Object(_) => document,
        };
        let object = node.as_object().expect("an expanded entity object");
        let types = object.get(&"@type").and_then(Value::as_array).map_or_default(|types| {
            types
                .iter()
                .map(|declared| declared.as_str().expect("a type IRI").parse().expect("a type name"))
                .collect()
        });
        let attributes = object
            .iter()
            .filter(|(key, _)| !key.starts_with('@'))
            .map(|(key, instances)| (attribute_name(key), instances_of(instances)))
            .collect();
        let id = object.get(&"@id").and_then(Value::as_str).map(str::to_owned);
        FixtureEntity { id, types, attributes }
    }
}

/// The fixture entities a hop may cross into, found by their `@id`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FixtureLinked<'a>(pub(crate) &'a [FixtureEntity]);

impl<'a> LinkedEntities<'a> for FixtureLinked<'a> {
    type Entity = &'a FixtureEntity;

    fn linked(self, object: &str, _declaration: TargetDeclaration) -> Option<&'a FixtureEntity> {
        self.0.iter().find(|entity| entity.id.as_deref() == Some(object))
    }
}

impl FixtureInstance {
    /// Decode one expanded attribute instance.
    pub(crate) fn from_expanded(instance: &Value) -> FixtureInstance {
        let object = instance.as_object().expect("an expanded attribute instance");
        let family = family_of(object);
        let value_key = family.value_key();
        let values = object
            .get(&value_key.as_str())
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |nodes| match family {
                AttributeType::ListProperty | AttributeType::ListRelationship => nodes
                    .first()
                    .and_then(|list| list.get("@list"))
                    .and_then(Value::as_array)
                    .map_or_else(Vec::new, |items| items.iter().map(item_of).collect()),
                AttributeType::GeoProperty => nodes.iter().map(geometry_of).collect(),
                AttributeType::Property
                | AttributeType::Relationship
                | AttributeType::VocabProperty
                | AttributeType::LanguageProperty
                | AttributeType::JsonProperty => nodes.iter().map(item_of).collect(),
            });
        let presence = if object.contains_key(&value_key.as_str()) {
            ValuePresence::Held
        } else {
            ValuePresence::Absent
        };
        let metadata = InstanceMetadata::iter()
            .flat_map(|member| {
                object
                    .get(&member.iri().as_str())
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(move |node| Some((member, node.get("@value").or_else(|| node.get("@id"))?.as_str()?.to_owned())))
            })
            .collect();
        let sub_attributes = object
            .iter()
            .filter(|(key, _)| !key.starts_with('@') && *key != value_key.as_str() && InstanceMetadata::iter().all(|member| member.iri().as_str() != *key))
            .map(|(key, instances)| (attribute_name(key), instances_of(instances)))
            .collect();
        FixtureInstance {
            family,
            values,
            presence,
            metadata,
            sub_attributes,
        }
    }
}

/// An attribute name read off a fixture key.
pub(crate) fn attribute_name(key: &str) -> AttributeName {
    key.parse().expect("an attribute name")
}

/// The instances an expanded attribute member holds.
fn instances_of(member: &Value) -> Vec<FixtureInstance> {
    member
        .as_array()
        .expect("an expanded attribute is an array of instances")
        .iter()
        .map(FixtureInstance::from_expanded)
        .collect()
}

/// The family an expanded instance belongs to: a `GeoProperty` by its declared
/// type, every other family by the value member it carries.
fn family_of(object: &Object) -> AttributeType {
    let declared_geo = object
        .get(&"@type")
        .and_then(Value::as_array)
        .is_some_and(|types| types.iter().any(|declared| declared.as_str() == Some(AttributeType::GeoProperty.iri_str())));
    if declared_geo {
        return AttributeType::GeoProperty;
    }
    FAMILY_SEARCH_ORDER
        .into_iter()
        .find(|family| object.contains_key(&family.value_key().as_str()))
        .unwrap_or(AttributeType::Property)
}

/// Decode one expanded value node.
pub(crate) fn item_of(node: &Value) -> FixtureItem {
    let Some(object) = node.as_object() else {
        return FixtureItem::Opaque;
    };
    if let Some(wrapped) = object.get(&OBJECT.as_str()).and_then(Value::as_array).and_then(|wrapped| wrapped.first()) {
        return item_of(wrapped);
    }
    if object.contains_key(&"@list") {
        return FixtureItem::Opaque;
    }
    if let Some(value) = object.get(&"@value") {
        let is_json = object.get(&"@type").and_then(Value::as_str) == Some("@json");
        if let (Some(text), Some(language)) = (value.as_str(), object.get(&"@language").and_then(Value::as_str)) {
            return FixtureItem::Literal(FixtureLiteral::Tagged {
                text: text.to_owned(),
                language: language.to_owned(),
            });
        }
        return match value.as_ref() {
            ValueRef::Number(_) if !is_json => FixtureItem::Literal(FixtureLiteral::Number(exact_number(value))),
            ValueRef::String(text) if !is_json => FixtureItem::Literal(FixtureLiteral::declared(object.get(&"@type").and_then(Value::as_str), text)),
            ValueRef::Bool(boolean) if !is_json => FixtureItem::Literal(FixtureLiteral::Boolean(boolean)),
            ValueRef::Null | ValueRef::Bool(_) | ValueRef::Number(_) | ValueRef::String(_) | ValueRef::Array(_) | ValueRef::Object(_) => {
                FixtureItem::Json(JsonLiteral::admit(&value.to_string()).expect("a JSON literal"))
            }
        };
    }
    let id = object.get(&"@id").and_then(Value::as_str).map(str::to_owned);
    let members: Vec<(AttributeName, Vec<FixtureItem>)> = object
        .iter()
        .filter(|(key, _)| !key.starts_with('@'))
        .map(|(key, values)| {
            (
                attribute_name(key),
                values.as_array().map_or_else(Vec::new, |values| values.iter().map(item_of).collect()),
            )
        })
        .collect();
    match id {
        Some(id) if members.is_empty() => FixtureItem::Reference(id),
        Some(id) => FixtureItem::Node(FixtureNode { id: Some(id), members }),
        None => FixtureItem::Node(FixtureNode { id: None, members }),
    }
}

impl FixtureItem {
    /// The item as the evaluator reads it.
    pub(crate) fn view(&self) -> ValueItem<'_, &FixtureNode> {
        match self {
            FixtureItem::Literal(literal) => ValueItem::Literal(literal.view()),
            FixtureItem::Json(json) => ValueItem::Json(RawJson::json_literal(json.piece())),
            FixtureItem::Reference(iri) => ValueItem::Reference(iri),
            FixtureItem::Node(node) => ValueItem::Node(node),
            FixtureItem::Geometry(_) => ValueItem::Geometry,
            FixtureItem::Opaque => ValueItem::Opaque,
        }
    }
}

impl<'a> QueriedEntity<'a> for &'a FixtureEntity {
    type Instance = &'a FixtureInstance;

    fn attribute_instances(self, attribute: &AttributeIri) -> impl Iterator<Item = &'a FixtureInstance> {
        self.attributes
            .iter()
            .filter(move |(name, _)| name.as_str() == attribute.as_str())
            .flat_map(|(_, instances)| instances)
    }

    fn types(self) -> impl Iterator<Item = &'a EntityTypeName> {
        self.types.iter()
    }
}

impl<'a> QueriedInstance<'a> for &'a FixtureInstance {
    type Node = &'a FixtureNode;
    type Geometry = &'a FixtureGeometry;

    fn family(self) -> AttributeType {
        self.family
    }

    fn values(self) -> impl Iterator<Item = ValueItem<'a, &'a FixtureNode>> {
        self.values.iter().map(FixtureItem::view)
    }

    fn geometry(self) -> Option<&'a FixtureGeometry> {
        self.values.iter().find_map(|item| match item {
            FixtureItem::Geometry(geometry) => Some(geometry),
            FixtureItem::Literal(_) | FixtureItem::Json(_) | FixtureItem::Reference(_) | FixtureItem::Node(_) | FixtureItem::Opaque => None,
        })
    }

    fn value_presence(self) -> ValuePresence {
        self.presence
    }

    fn language_values(self, wanted: LanguageSelector<'_>, matching: LanguageMatching) -> impl Iterator<Item = ValueItem<'a, &'a FixtureNode>> {
        let family = self.family;
        self.values
            .iter()
            .filter(move |item| {
                family == AttributeType::LanguageProperty
                    && matches!(item, FixtureItem::Literal(FixtureLiteral::Tagged { language: tag, .. })
                        if LanguageTag::try_from(tag.as_str()).is_ok_and(|tag| wanted.admits(&tag, matching)))
            })
            .map(FixtureItem::view)
    }

    fn sub_attribute_instances(self, name: &AttributeName) -> impl Iterator<Item = &'a FixtureInstance> {
        self.sub_attributes
            .iter()
            .find(|(sub_attribute, _)| sub_attribute == name)
            .into_iter()
            .flat_map(|(_, instances)| instances)
    }

    fn metadata(self, member: InstanceMetadata) -> impl Iterator<Item = Cow<'a, str>> {
        self.metadata
            .iter()
            .filter(move |(held, _)| *held == member)
            .map(|(_, text)| Cow::Borrowed(text.as_str()))
    }
}

impl<'a> QueriedValueNode<'a> for &'a FixtureNode {
    fn id(self) -> Option<&'a str> {
        self.id.as_deref()
    }

    fn member_values(self, member: &AttributeName) -> Option<impl Iterator<Item = ValueItem<'a, &'a FixtureNode>>> {
        self.members
            .iter()
            .find(|(name, _)| name == member)
            .map(|(_, values)| values.iter().map(FixtureItem::view))
    }
}

/// The exact number a fixture value holds: the spelling a raw number keeps,
/// the number a parsed one reads as otherwise.
fn exact_number(value: &Value) -> JsonNumber {
    let spelling = value.as_raw_number().map_or_else(|| value.to_string(), |raw| raw.as_str().to_owned());
    JsonNumber::from_str(&spelling).expect("an exact number")
}

/// A target value as the JSON it compares like, so expectations read as the
/// JSON a client wrote.
pub(crate) fn target_json(value: &TargetValue<'_>) -> Value {
    match value {
        TargetValue::Number(number) => sonic_rs::from_str(&number.to_string()).expect("an exact number spells a JSON number"),
        TargetValue::Text(text) => Value::from(text.as_ref()),
        TargetValue::Boolean(boolean) => Value::from(*boolean),
        TargetValue::Json(json) => sonic_rs::from_str(json.piece().text()).expect("the JSON a literal spells"),
        TargetValue::Array(elements) => elements.iter().map(target_json).collect(),
        TargetValue::Time(time) => Value::from(&time.to_string()),
        TargetValue::NonFiniteNumber(value) => Value::from(&value.to_string()),
        TargetValue::Structure => Value::from(Object::new()),
    }
}
