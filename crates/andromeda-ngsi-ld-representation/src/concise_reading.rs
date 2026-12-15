//! What a compact node written where an attribute stands is (ETSI GS CIM 009
//! v1.9.1 clause 4.5.2.3 and its siblings).
//!
//! An attribute, or a sub-attribute, may be written normalized, concisely, or
//! as a bare value, and which of the three a node is decides what it means.
//! The reading is stated here once, because three parties have to agree on it
//! exactly: the validation that refuses a node the clauses do not admit, the
//! rewrite into the normalized representation that reads the admitted ones,
//! and the concise rendering, which may only write a node that reads back as
//! the attribute it renders.
//!
//! An object reads as:
//!
//! - an instance of the attribute type its `type` member names, since clause
//!   4.5.2.3 treats an object carrying a `type` as a normalized attribute; a
//!   `type` naming a `GeoJSON` geometry beside its coordinates is instead the
//!   bare geometry the same clause's geospatial exception makes a
//!   `GeoProperty`'s value, and any other `type` is refused;
//! - without a `type`, an instance of the family whose value member it carries
//!   (clauses 4.5.3.3, 4.5.18.3, 4.5.20.3, 4.5.21.3, 4.5.22.3, 4.5.24.3), or,
//!   carrying `value` alone of them, a Property (a `GeoProperty` when that
//!   value is a geometry), since clause 4.5.2.3 infers `Property` "by the
//!   presence of the "value" attribute";
//! - and otherwise the value of an implicit Property.
//!
//! An array reads as the instances of a multi-attribute when every element is
//! an instance (clause 4.5.5), as the value of an implicit Property when no
//! element is, and is refused when it mixes the two.

use crate::compact_node::{CompactNode, NodeMembers, NodeShape};
use andromeda_ngsi_ld_geometry::geometry_object_type::GeometryObjectType;
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use std::{borrow::Borrow, str::FromStr};

/// What one object written where an attribute stands reads as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectReading {
    /// An instance of the attribute type it declares or implies.
    Instance(AttributeType),
    /// A bare `GeoJSON` geometry: the value of a `GeoProperty`.
    GeoPropertyValue,
    /// The value of an implicit Property.
    PropertyValue,
}

/// Why an object written where an attribute stands is no node the clauses
/// admit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectRefusal {
    /// Its `type` names neither an attribute type (clause 5.2.4) nor a
    /// geometry.
    NotAnAttributeType(strum::ParseError),
    /// Its `type` is not a string.
    TypeNotAString,
    /// Its `type` names a geometry, but the member holding the geometry's
    /// coordinates is missing.
    GeometryWithoutCoordinates,
    /// It declares no `type` and carries the value members of several
    /// families.
    SeveralValueMembers,
}

/// What an array written where an attribute stands reads as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayReading {
    /// The instances of a multi-attribute.
    Instances,
    /// The value of an implicit Property.
    PropertyValue,
}

/// Why an array written where an attribute stands is no node the clauses
/// admit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayRefusal {
    /// One of its elements is refused.
    Element {
        /// Where the element stands in the array.
        index: usize,
        /// Why it is refused.
        refusal: ObjectRefusal,
    },
    /// Some of its elements are instances and some are not, so it is neither
    /// the instances of a multi-attribute nor one value.
    MixedInstancesAndValues,
}

/// Read one object written where an attribute stands.
///
/// # Errors
///
/// Returns the [`ObjectRefusal`] of an object the clauses do not admit there.
pub fn read_object<'n, N: CompactNode<'n>>(object: &NodeMembers<'n, N>) -> Result<ObjectReading, ObjectRefusal> {
    match object.get(keyword::TYPE_ALIAS).map(CompactNode::shape) {
        Some(NodeShape::String(token)) => read_declared(object, &token),
        Some(NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Array(_) | NodeShape::Object(_) | NodeShape::Geometry(_)) => {
            Err(ObjectRefusal::TypeNotAString)
        }
        None => read_typeless(object),
    }
}

/// Read one array written where an attribute stands.
///
/// # Errors
///
/// Returns the [`ArrayRefusal`] of an array holding a refused element or
/// mixing instances with values.
pub fn read_array<'n, N: CompactNode<'n>, E, S: Borrow<NodeShape<'n, E, NodeMembers<'n, N>>>>(
    items: impl IntoIterator<Item = S>,
) -> Result<ArrayReading, ArrayRefusal> {
    let mut tally = ArrayTally::default();
    items.into_iter().try_for_each(|item| tally.read(item.borrow()))?;
    tally.reading()
}

/// The members of an object as the reading of its shape looks at them.
pub trait ShapedMembers<'n, N> {
    /// The members the object's shape is read from.
    fn shaped(&self) -> &NodeMembers<'n, N>;
}

impl<'n, N> ShapedMembers<'n, N> for NodeMembers<'n, N> {
    fn shaped(&self) -> &NodeMembers<'n, N> {
        self
    }
}

/// The reading of an array written where an attribute stands, taken one
/// element at a time, so the elements need not be held together to be read.
#[derive(Debug, Default)]
pub struct ArrayTally {
    /// The elements read.
    elements: usize,
    /// The elements read that are instances.
    instances: usize,
}

impl ArrayTally {
    /// Read the next element, shaped as `item`.
    ///
    /// # Errors
    ///
    /// Returns [`ArrayRefusal::Element`] for an element the clauses do not
    /// admit, located at its place in the array.
    pub fn read<'n, N: CompactNode<'n>, E, M: ShapedMembers<'n, N>>(&mut self, item: &NodeShape<'n, E, M>) -> Result<(), ArrayRefusal> {
        let index = self.elements;
        let instance = is_instance(item).map_err(|refusal| ArrayRefusal::Element { index, refusal })?;
        self.elements += 1;
        self.instances += usize::from(instance);
        Ok(())
    }

    /// What the elements read make the array.
    ///
    /// # Errors
    ///
    /// Returns [`ArrayRefusal::MixedInstancesAndValues`] when some of them are
    /// instances and some are not.
    pub const fn reading(&self) -> Result<ArrayReading, ArrayRefusal> {
        match self.instances {
            0 => Ok(ArrayReading::PropertyValue),
            all if all == self.elements => Ok(ArrayReading::Instances),
            _ => Err(ArrayRefusal::MixedInstancesAndValues),
        }
    }
}

/// The family an object declaring no `type` implies through the value member
/// of one of the six families other than Property and `GeoProperty`, or
/// `None` when it carries none of them.
///
/// # Errors
///
/// Returns [`ObjectRefusal::SeveralValueMembers`] for an object carrying the
/// value members of two families.
pub fn value_member_family<'n, N: CompactNode<'n>>(object: &NodeMembers<'n, N>) -> Result<Option<AttributeType>, ObjectRefusal> {
    AttributeType::ALL
        .into_iter()
        .filter(|family| family.compact_value_key() != compact_properties::VALUE && object.contains(family.compact_value_key()))
        .try_fold(None, |found, family| match found {
            None => Ok(Some(family)),
            Some(_) => Err(ObjectRefusal::SeveralValueMembers),
        })
}

/// The family an instance declaring no `type` and carrying `value` is: a
/// `GeoProperty` when the value resolves to a `GeoJSON` geometry, a Property
/// otherwise (clause 4.5.2.3, "type").
#[must_use]
pub fn typeless_value_family<'n, N: CompactNode<'n>>(value: N) -> AttributeType {
    match value.shape() {
        NodeShape::Geometry(_) => AttributeType::GeoProperty,
        NodeShape::Object(members) if is_geometry(&members) => AttributeType::GeoProperty,
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Object(_) => {
            AttributeType::Property
        }
    }
}

/// The family a value written bare, with nothing around it, reads back as the
/// value of: a Property or a `GeoProperty`, or `None` when it reads as
/// something else or is refused.
#[must_use]
pub fn bare_value_family<'n, N: CompactNode<'n>>(value: N) -> Option<AttributeType> {
    match value.shape() {
        NodeShape::Object(object) => match read_object(&object) {
            Ok(ObjectReading::PropertyValue) => Some(AttributeType::Property),
            Ok(ObjectReading::GeoPropertyValue) => Some(AttributeType::GeoProperty),
            Ok(ObjectReading::Instance(_)) | Err(_) => None,
        },
        NodeShape::Array(items) => match read_array(items.iter().map(|item| item.shape())) {
            Ok(ArrayReading::PropertyValue) => Some(AttributeType::Property),
            Ok(ArrayReading::Instances) | Err(_) => None,
        },
        NodeShape::Geometry(_) => Some(AttributeType::GeoProperty),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) => Some(AttributeType::Property),
    }
}

/// Read an object whose `type` member is the string `token`.
fn read_declared<'n, N: CompactNode<'n>>(object: &NodeMembers<'n, N>, token: &str) -> Result<ObjectReading, ObjectRefusal> {
    match (AttributeType::from_str(token), coordinates_member(token)) {
        (Ok(family), _) => Ok(ObjectReading::Instance(family)),
        (Err(_), Some(member)) if object.contains(member) => Ok(ObjectReading::GeoPropertyValue),
        (Err(_), Some(_)) => Err(ObjectRefusal::GeometryWithoutCoordinates),
        (Err(source), None) => Err(ObjectRefusal::NotAnAttributeType(source)),
    }
}

/// Read an object declaring no `type`.
///
/// A `value` written under a term that redefines it is left to the JSON-LD
/// processor, which reads every value of an instance naming no family as a
/// Property value, the one written under `value` beside it included, so an
/// object holding such a `value` is a Property, wherever it stands among the
/// members, without the value being read.
fn read_typeless<'n, N: CompactNode<'n>>(object: &NodeMembers<'n, N>) -> Result<ObjectReading, ObjectRefusal> {
    if let Some(family) = value_member_family(object)? {
        return Ok(ObjectReading::Instance(family));
    }
    let values = || object.named().filter(|(name, _)| *name == compact_properties::VALUE);
    if values().any(|(name, _)| name.redefining_term().is_some()) {
        return Ok(ObjectReading::Instance(AttributeType::Property));
    }
    Ok(values().last().map_or(ObjectReading::PropertyValue, |(_, value)| {
        ObjectReading::Instance(typeless_value_family(*value))
    }))
}

/// Whether one element of an array, shaped as `item`, reads as an attribute
/// instance.
fn is_instance<'n, N: CompactNode<'n>, E, M: ShapedMembers<'n, N>>(item: &NodeShape<'n, E, M>) -> Result<bool, ObjectRefusal> {
    match item {
        NodeShape::Object(object) => read_object(object.shaped()).map(|reading| matches!(reading, ObjectReading::Instance(_))),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => Ok(false),
    }
}

/// Whether an object is a `GeoJSON` geometry: a geometry `type` beside the
/// member holding its coordinates.
fn is_geometry<'n, N: CompactNode<'n>>(object: &NodeMembers<'n, N>) -> bool {
    object
        .get(keyword::TYPE_ALIAS)
        .and_then(CompactNode::text)
        .and_then(|token| coordinates_member(&token))
        .is_some_and(|member| object.contains(member))
}

/// The member a geometry whose `type` is `token` holds what it is made of in,
/// or `None` when `token` names no `GeoJSON` geometry type.
///
/// A `GeometryCollection` is read as a geometry too: clause 4.7.1 admits no
/// `GeoProperty` of it, and reading it as one routes it to the geometry
/// validation that refuses it, rather than letting it pass as an ordinary
/// Property value.
fn coordinates_member(token: &str) -> Option<&'static str> {
    token.parse().ok().map(|object_type: GeometryObjectType| object_type.holding_member().as_str())
}

#[cfg(test)]
mod tests {
    use crate::{
        compact_node::{CompactNode, NodeShape, context_reading::ContextReading},
        concise_reading::{self, ArrayReading, ArrayRefusal, ObjectReading, ObjectRefusal},
        container_terms::ContainerTerms,
        core_term_aliases::CoreTermAliases,
        written_json::WrittenJson,
    };
    use andromeda_json_literal::piece::JsonPiece;
    use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
    use sonic_rs::{Value, json};

    /// The reading of the object `value` is, from the text it is written as.
    fn read_from_text(value: &Value) -> Result<ObjectReading, ObjectRefusal> {
        let written = WrittenJson::of(value);
        match written.node().shape() {
            NodeShape::Object(members) => concise_reading::read_object(&members),
            other @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_)) => {
                panic!("an object: {other:?}")
            }
        }
    }

    /// The reading of the array `value` is, from the text it is written as.
    fn read_array_of(value: &Value) -> Result<ArrayReading, ArrayRefusal> {
        let written = WrittenJson::of(value);
        match written.node().shape() {
            NodeShape::Array(items) => concise_reading::read_array(items.iter().map(|item| item.shape())),
            other @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_)) => {
                panic!("an array: {other:?}")
            }
        }
    }

    /// The family a bare value reads back as, from the text it is written as.
    fn bare_value_family(value: &Value) -> Option<AttributeType> {
        concise_reading::bare_value_family(WrittenJson::of(value).node())
    }

    /// The family of a typeless value, from the text it is written as.
    fn typeless_value_family(value: &Value) -> AttributeType {
        concise_reading::typeless_value_family(WrittenJson::of(value).node())
    }

    #[test]
    fn an_object_declaring_an_attribute_type_is_an_instance_of_it() {
        for family in AttributeType::ALL {
            let node = json!({"type": family.to_string(), family.compact_value_key(): 1});
            pretty_assertions::assert_eq!(read_from_text(&node), Ok(ObjectReading::Instance(family)), "{family}");
        }
    }

    #[test]
    fn a_bare_geometry_is_a_geo_property_value() {
        for node in [
            json!({"type": "Point", "coordinates": [1.0, 2.0]}),
            json!({"type": "GeometryCollection", "geometries": []}),
        ] {
            pretty_assertions::assert_eq!(read_from_text(&node), Ok(ObjectReading::GeoPropertyValue), "{node}");
        }
    }

    /// Clause 4.7.1 and IETF RFC 7946 section 3.1: a geometry is its type
    /// together with its coordinates.
    #[test]
    fn a_geometry_type_without_its_coordinates_is_refused() {
        for node in [json!({"type": "Point"}), json!({"type": "GeometryCollection", "coordinates": []})] {
            pretty_assertions::assert_eq!(read_from_text(&node), Err(ObjectRefusal::GeometryWithoutCoordinates), "{node}");
        }
    }

    /// Clause 4.5.2.3 treats an object carrying a `type` as a normalized
    /// attribute, whose `type` clause 5.2.4 confines to eight tokens.
    #[test]
    fn a_type_naming_no_attribute_type_is_refused() {
        for node in [json!({"type": "Feature", "x": 1}), json!({"type": "Propertyy", "value": 1})] {
            pretty_assertions::assert_eq!(
                read_from_text(&node),
                Err(ObjectRefusal::NotAnAttributeType(strum::ParseError::VariantNotFound)),
                "{node}"
            );
        }
    }

    #[test]
    fn a_type_that_is_not_a_string_is_refused() {
        for node in [json!({"type": 7, "value": 1}), json!({"type": ["Property"], "value": 1})] {
            pretty_assertions::assert_eq!(read_from_text(&node), Err(ObjectRefusal::TypeNotAString), "{node}");
        }
    }

    #[test]
    fn a_typeless_object_with_one_value_member_is_that_family() {
        for (node, family) in [
            (json!({"object": "urn:ngsi-ld:X:1"}), AttributeType::Relationship),
            (json!({"languageMap": {"en": "x"}}), AttributeType::LanguageProperty),
            (json!({"vocab": "x"}), AttributeType::VocabProperty),
            (json!({"valueList": [1]}), AttributeType::ListProperty),
            (json!({"objectList": ["urn:ngsi-ld:X:1"]}), AttributeType::ListRelationship),
            (json!({"json": {"k": 1}}), AttributeType::JsonProperty),
        ] {
            pretty_assertions::assert_eq!(read_from_text(&node), Ok(ObjectReading::Instance(family)), "{node}");
        }
    }

    #[test]
    fn a_typeless_object_with_two_value_members_is_refused() {
        let node = json!({"object": "urn:ngsi-ld:X:1", "languageMap": {"en": "x"}});
        pretty_assertions::assert_eq!(read_from_text(&node), Err(ObjectRefusal::SeveralValueMembers));
    }

    /// Clause 4.5.2.3, "type": "If missing, "Property" can be inferred by the
    /// presence of the "value" attribute", with or without sub-attributes.
    #[test]
    fn a_typeless_object_with_value_is_a_property_instance() {
        for node in [json!({"value": 42}), json!({"value": 42, "accuracy": 0.5}), json!({"value": {"value": 5}})] {
            pretty_assertions::assert_eq!(read_from_text(&node), Ok(ObjectReading::Instance(AttributeType::Property)), "{node}");
        }
    }

    /// The exception the same clause makes for a geospatial value.
    #[test]
    fn a_typeless_object_whose_value_is_a_geometry_is_a_geo_property_instance() {
        let node = json!({"value": {"type": "Point", "coordinates": [1.0, 2.0]}});
        pretty_assertions::assert_eq!(read_from_text(&node), Ok(ObjectReading::Instance(AttributeType::GeoProperty)));
    }

    /// A `value` written under a term that redefines it is the JSON-LD
    /// processor's to expand, and an instance naming no family reads every
    /// value it expands to as a Property value whatever it holds, so the
    /// geospatial exception is not read off a value written under such a term,
    /// nor off a geometry written beside one, in either order.
    #[test]
    fn a_typeless_object_whose_value_is_under_a_redefining_term_is_a_property_instance() {
        let mut aliases = CoreTermAliases::none();
        aliases.redefine("v", "value");
        aliases.alias("w", "value");
        let containers = ContainerTerms::none();
        let reading = ContextReading::new(&aliases, &containers);
        for (written, family) in [
            (r#"{"v": {"type": "Point", "coordinates": [1.0, 2.0]}}"#, AttributeType::Property),
            (r#"{"w": {"type": "Point", "coordinates": [1.0, 2.0]}}"#, AttributeType::GeoProperty),
            (r#"{"v": 1, "value": {"type": "Point", "coordinates": [1.0, 2.0]}}"#, AttributeType::Property),
            (r#"{"value": {"type": "Point", "coordinates": [1.0, 2.0]}, "v": 1}"#, AttributeType::Property),
        ] {
            let text = written.to_owned();
            let NodeShape::Object(members) = reading.read(JsonPiece::new(&text)).shape() else {
                panic!("an object: {written}");
            };
            pretty_assertions::assert_eq!(concise_reading::read_object(&members), Ok(ObjectReading::Instance(family)), "{written}");
        }
    }

    /// The other family's value member names the family; the `value` it then
    /// carries is refused for that family after expansion.
    #[test]
    fn a_typeless_object_with_value_and_another_value_member_is_that_family() {
        let node = json!({"value": 1, "object": "urn:ngsi-ld:X:1"});
        pretty_assertions::assert_eq!(read_from_text(&node), Ok(ObjectReading::Instance(AttributeType::Relationship)));
    }

    #[test]
    fn any_other_object_is_a_property_value() {
        for node in [json!({"a": 1}), json!({}), json!({"Type": "Point", "coordinates": [1.0, 2.0]})] {
            pretty_assertions::assert_eq!(read_from_text(&node), Ok(ObjectReading::PropertyValue), "{node}");
        }
    }

    #[test]
    fn an_array_of_instances_reads_as_instances() {
        let node = json!([{"value": 25, "datasetId": "urn:ngsi-ld:Dataset:a"}, {"type": "Property", "value": 30}]);
        pretty_assertions::assert_eq!(read_array_of(&node), Ok(ArrayReading::Instances));
    }

    #[test]
    fn an_array_of_values_reads_as_a_value() {
        for node in [
            json!([1, 2]),
            json!([]),
            json!([{"a": 1}]),
            json!([{"type": "Point", "coordinates": [1.0, 2.0]}]),
        ] {
            pretty_assertions::assert_eq!(read_array_of(&node), Ok(ArrayReading::PropertyValue), "{node}");
        }
    }

    #[test]
    fn an_array_mixing_instances_and_values_is_refused() {
        let node = json!([{"value": 25, "datasetId": "urn:ngsi-ld:Dataset:a"}, 30]);
        pretty_assertions::assert_eq!(read_array_of(&node), Err(ArrayRefusal::MixedInstancesAndValues));
    }

    #[test]
    fn a_refused_element_refuses_its_array() {
        let node = json!([1, {"type": "Feature"}]);
        pretty_assertions::assert_eq!(
            read_array_of(&node),
            Err(ArrayRefusal::Element {
                index: 1,
                refusal: ObjectRefusal::NotAnAttributeType(strum::ParseError::VariantNotFound),
            })
        );
    }

    #[test]
    fn bare_value_family_is_what_a_bare_value_reads_back_as() {
        for value in [json!(42), json!("text"), json!({"a": 1}), json!(["a"]), json!([])] {
            pretty_assertions::assert_eq!(bare_value_family(&value), Some(AttributeType::Property), "{value}");
        }
        pretty_assertions::assert_eq!(
            bare_value_family(&json!({"type": "Point", "coordinates": [1.0, 2.0]})),
            Some(AttributeType::GeoProperty)
        );
        for value in [
            json!({"type": "Feature"}),
            json!({"object": "urn:ngsi-ld:X:1"}),
            json!({"value": 1}),
            json!([{"object": "urn:ngsi-ld:X:1"}]),
            json!([{"value": 1}, 2]),
        ] {
            pretty_assertions::assert_eq!(bare_value_family(&value), None, "{value}");
        }
    }

    #[test]
    fn typeless_value_family_is_geo_property_only_for_a_geometry() {
        pretty_assertions::assert_eq!(
            typeless_value_family(&json!({"type": "Point", "coordinates": [1.0, 2.0]})),
            AttributeType::GeoProperty
        );
        for value in [json!(42), json!({"type": "Feature"}), json!(r#"{"type": "Point", "coordinates": [1.0, 2.0]}"#)] {
            pretty_assertions::assert_eq!(typeless_value_family(&value), AttributeType::Property, "{value}");
        }
    }
}
