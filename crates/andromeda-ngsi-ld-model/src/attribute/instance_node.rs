//! Reading one attribute instance of a known family from the members of a
//! compact node.
//!
//! The instance is the family its `type` names or its value member implies,
//! built from the members [`InstanceMembers`] sorted out for that family. A
//! member the family requires and does not find, or a member that does not
//! decode as what the family holds in it, refuses the instance, located at the
//! member. A value member written under a term that redefines its core term,
//! or a typed one (an `objectList`, a geometry) holding a member written under
//! one, is held as written, and the family's value member says so.

use crate::{
    attribute::{
        common_fields::CommonAttributeFields,
        geo_property::GeoProperty,
        geo_property_value::{GeoPropertyValue, GeoValueRefusal},
        inline_entity::inline_entities,
        instance::Attribute,
        instance_member::{InstanceMembers, SortedValue},
        json_property::JsonProperty,
        language_property::{LanguageMap, LanguageProperty},
        list_property::ListProperty,
        list_relationship::ListRelationship,
        member_value_reading::{object_list, optional_member, optional_member_within, refused_member},
        one_or_many::OneOrMany,
        property::Property,
        relationship::Relationship,
        unit_code_member::unit_code_member,
        value::NgsiLdValue,
        value_member::ValueMember,
        vocab_property::VocabProperty,
    },
    compact_member::decoded,
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
    redefined_reading::hold_as_core,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, uri::Uri};
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, NodeShape, compact_member_name::CompactMemberName, redefined_scan::holds_redefined_member},
    redefined_members::RedefinedMembers,
    string_literal::string_literal,
    value_budget::ValueBudget,
};
use andromeda_ngsi_ld_vocabulary::compact::properties as compact_properties;
use serde::de::{DeserializeOwned, DeserializeSeed};
use std::{borrow::Cow, mem};

impl Attribute {
    /// The instance of `family` the members `members` of a compact object
    /// written under the attribute name `name` are, handed over in written
    /// order.
    ///
    /// # Errors
    ///
    /// Returns [`NodeReadError::Refused`] when the members are no instance of
    /// `family`, located at the member at fault.
    pub(crate) fn from_members<'n, N: CompactNode<'n>>(
        name: &str,
        family: AttributeType,
        members: impl IntoIterator<Item = (CompactMemberName<'n>, N)>,
    ) -> Result<Attribute, NodeReadError> {
        let mut members = InstanceMembers::sorted(name, family, members)?;
        let value_member = RefusedMember::Value(family);
        let previous_member = RefusedMember::Previous(family);
        let value = match members.value {
            None => Err(NodeReadError::from(NodeRefusal::Missing { member: value_member })),
            Some(SortedValue::Node(value)) => required(value, value_member).map(SortedValue::Node),
            Some(SortedValue::Redefined) => Ok(SortedValue::Redefined),
        };
        let held = mem::take(&mut members.redefined);
        let mut common = members.common(held)?;
        let value_type = optional_member(members.value_type, RefusedMember::ValueType)?;
        let unit_code = unit_code_member(name, members.unit_code)?;
        Ok(match family {
            AttributeType::Property => Attribute::Property(Property {
                value: value_member_read(value?, |value| property_value(name, value, value_member))?,
                unit_code,
                value_type,
                previous_value: optional_present(members.previous, previous_member, |previous| ngsi_ld_value(previous, previous_member))?,
                entity_id_sealed: optional_present(members.entity_id_sealed, RefusedMember::EntityIdSealed, |seal| {
                    string_member(seal, RefusedMember::EntityIdSealed)
                })?,
                entity_type_sealed: optional_present(members.entity_type_sealed, RefusedMember::EntityTypeSealed, |seal| {
                    json(seal, RefusedMember::EntityTypeSealed)
                })?,
                common,
            }),
            AttributeType::Relationship => Attribute::Relationship(Relationship {
                object: value_member_read(value?, |value| relationship_object(value, value_member))?,
                object_type: optional_member(members.object_type, RefusedMember::ObjectType)?,
                previous_object: optional_member_within(members.previous, previous_member, OneOrMany::within)?,
                entity: optional_present(members.inline, RefusedMember::Entity, |inline| inline_entities(inline, RefusedMember::Entity))?,
                common,
            }),
            AttributeType::VocabProperty => Attribute::VocabProperty(VocabProperty {
                vocab: value_member_read(value?, |value| member_within(value, value_member, OneOrMany::within))?,
                value_type,
                previous_vocab: optional_member_within(members.previous, previous_member, OneOrMany::within)?,
                common,
            }),
            AttributeType::GeoProperty => Attribute::GeoProperty(GeoProperty {
                value: typed_value_member(value?, &mut common.redefined, family.compact_value_key(), |value| {
                    geo_value(value, value_member)
                })?,
                unit_code,
                value_type,
                previous_value: optional_typed_member(members.previous, &mut common.redefined, family.previous_key(), |previous| {
                    optional_present(previous, previous_member, |previous| geo_value(previous, previous_member))
                })?,
                common,
            }),
            AttributeType::LanguageProperty => Attribute::LanguageProperty(LanguageProperty {
                language_map: value_member_read(value?, |value| member_within(value, value_member, LanguageMap::within))?,
                value_type,
                previous_language_map: optional_member_within(members.previous, previous_member, LanguageMap::within)?,
                common,
            }),
            AttributeType::JsonProperty => Attribute::JsonProperty(JsonProperty {
                json: value_member_read(value?, |value| json(value, value_member))?,
                value_type,
                previous_json: optional_present(members.previous, previous_member, |previous| json(previous, previous_member))?,
                common,
            }),
            AttributeType::ListProperty => Attribute::ListProperty(ListProperty {
                value_list: value_member_read(value?, |value| value_list(value, value_member))?,
                unit_code,
                value_type,
                previous_value_list: optional_present(members.previous, previous_member, |previous| value_list(previous, previous_member))?,
                common,
            }),
            AttributeType::ListRelationship => Attribute::ListRelationship(ListRelationship {
                object_list: typed_value_member(value?, &mut common.redefined, family.compact_value_key(), |value| {
                    object_list(value, value_member)
                })?,
                object_type: optional_member(members.object_type, RefusedMember::ObjectType)?,
                entity_list: optional_present(members.inline, RefusedMember::EntityList, |inline| {
                    inline_entities(inline, RefusedMember::EntityList)
                })?,
                previous_object_list: optional_typed_member(members.previous, &mut common.redefined, family.previous_key(), |previous| {
                    optional_present(previous, previous_member, |previous| object_list(previous, previous_member))
                })?,
                common,
            }),
        })
    }

    /// The concise Property a bare value written where an attribute stands
    /// abbreviates (clause 4.5.2.3).
    ///
    /// # Errors
    ///
    /// Returns the refusal of the value.
    pub(crate) fn concise_property<'n, N: CompactNode<'n>>(value: N) -> Result<Attribute, NodeReadError> {
        let member = RefusedMember::Value(AttributeType::Property);
        let value = NgsiLdValue::from_node(value).map_err(|refusal| NodeReadError::from(value_refusal(member, refusal)))?;
        Ok(Attribute::Property(Property {
            value: ValueMember::Read(value),
            unit_code: None,
            value_type: None,
            previous_value: None,
            entity_id_sealed: None,
            entity_type_sealed: None,
            common: CommonAttributeFields::default(),
        }))
    }

    /// The concise `GeoProperty` a bare geometry written where an attribute
    /// stands abbreviates (clause 4.7.3).
    ///
    /// # Errors
    ///
    /// Returns the refusal of the geometry.
    pub(crate) fn concise_geo_property<'n, N: CompactNode<'n>>(geometry: N) -> Result<Attribute, NodeReadError> {
        let family = AttributeType::GeoProperty;
        let member = RefusedMember::Value(family);
        let mut common = CommonAttributeFields::default();
        let value = typed_value_member(SortedValue::Node(geometry), &mut common.redefined, family.compact_value_key(), |geometry| {
            GeoPropertyValue::from_node(geometry).map_err(|refusal| NodeReadError::from(geo_refusal(member, refusal)))
        })?;
        Ok(Attribute::GeoProperty(GeoProperty {
            value,
            unit_code: None,
            value_type: None,
            previous_value: None,
            common,
        }))
    }
}

/// The family's value member read by `read`, or marked as held when it was
/// written under a term that redefines its core term.
fn value_member_read<T, N>(value: SortedValue<N>, read: impl FnOnce(N) -> Result<T, NodeReadError>) -> Result<ValueMember<T>, NodeReadError> {
    match value {
        SortedValue::Node(value) => read(value).map(ValueMember::Read),
        SortedValue::Redefined => Ok(ValueMember::Redefined),
    }
}

/// A family's value member decoded whole as a typed member (a geometry, an
/// `objectList`) by `read`, held in `held` under its core key `key` when a
/// member inside it is written under a term that redefines its core term.
pub(crate) fn typed_value_member<'n, T, N: CompactNode<'n>>(
    value: SortedValue<N>,
    held: &mut RedefinedMembers,
    key: &'static str,
    read: impl FnOnce(N) -> Result<T, NodeReadError>,
) -> Result<ValueMember<T>, NodeReadError> {
    match value {
        SortedValue::Node(value) if holds_redefined_member(value) => {
            hold_as_core(held, key, value)?;
            Ok(ValueMember::Redefined)
        }
        other @ (SortedValue::Node(_) | SortedValue::Redefined) => value_member_read(other, read),
    }
}

/// An optional typed member (a previous geometry or `objectList`) read by
/// `read`, held in `held` under its core key `key` and left unset when a
/// member inside it is written under a term that redefines its core term.
fn optional_typed_member<'n, T, N: CompactNode<'n>>(
    member: Option<N>,
    held: &mut RedefinedMembers,
    key: &'static str,
    read: impl FnOnce(Option<N>) -> Result<Option<T>, NodeReadError>,
) -> Result<Option<T>, NodeReadError> {
    match member {
        Some(member) if holds_redefined_member(member) => {
            hold_as_core(held, key, member)?;
            Ok(None)
        }
        other => read(other),
    }
}

/// A required member: present, and not JSON `null` (clause 5.2.1).
pub(crate) fn required<'n, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<N, NodeReadError> {
    if node.is_null() {
        Err(refused_member(name, NodeRefusal::Null))
    } else {
        Ok(node)
    }
}

/// Decode a required member by the seed `seed_for` builds from the budget of
/// values the member's entity may still hold.
pub(crate) fn member_within<'n, T, S, N>(node: N, name: RefusedMember, seed_for: impl FnOnce(Option<&'n ValueBudget>) -> S) -> Result<T, NodeReadError>
where
    S: for<'de> DeserializeSeed<'de, Value = T>,
    N: CompactNode<'n>,
{
    node.decoded_by(seed_for(node.value_budget()))
        .map_err(|source| refused_member(name, NodeRefusal::Member { member: name, source }))
}

/// The object of a Relationship: the URI the node carries, recorded as the
/// one value it is, or the node decoded as one URI or several.
fn relationship_object<'n, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<OneOrMany<Uri>, NodeReadError> {
    match node.stored_uri() {
        // clone: the typed Relationship owns its object, the writer keeps the URI
        Some(uri) => Ok(OneOrMany::recorded_one(uri.clone(), node.value_budget())),
        None => member_within(node, name, OneOrMany::within),
    }
}

/// Decode a required member as a `T`.
pub(crate) fn member<'n, T: DeserializeOwned, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<T, NodeReadError> {
    decoded(node).map_err(|source| refused_member(name, NodeRefusal::Member { member: name, source }))
}

/// Read a member named `name` that may be absent with `read`; a JSON `null`
/// is no value of any member (clause 5.2.1).
pub(crate) fn optional_present<'n, T, N: CompactNode<'n>>(
    node: Option<N>,
    name: RefusedMember,
    read: impl FnOnce(N) -> Result<T, NodeReadError>,
) -> Result<Option<T>, NodeReadError> {
    node.map(|node| required(node, name).and_then(read)).transpose()
}

/// The refusal of a value the member `member` holds.
pub(crate) const fn value_refusal(member: RefusedMember, source: JsonLiteralError) -> NodeRefusal {
    NodeRefusal::Literal { member, source }
}

/// The refusal of a geometry the member `member` holds.
pub(crate) fn geo_refusal(member: RefusedMember, refusal: GeoValueRefusal) -> NodeRefusal {
    match refusal {
        GeoValueRefusal::Typed(source) => NodeRefusal::Geometry { member, source },
        GeoValueRefusal::Written(source) => NodeRefusal::Member { member, source },
        GeoValueRefusal::Geometry(source) => NodeRefusal::Value { member, source },
        GeoValueRefusal::Literal(source) => NodeRefusal::ValueObject { member, source },
        GeoValueRefusal::EncodedText(source) => NodeRefusal::EncodedText { member, source },
        GeoValueRefusal::EmbeddedContext(source) => NodeRefusal::EmbeddedContext { member, source },
    }
}

/// The value of a Property written under the attribute name `attribute`.
///
/// The Property written under `scope` is an instance of the Scope history of
/// a temporal representation (clause 4.5.6), since an Entity holds its Scopes
/// in its own `scope` member and no attribute instance holds one (clause 4.18).
/// Its value is the Scope or the Scopes in force, which Table 5.2.4-1 types as
/// String or String[], so it is read as [`string_member`] reads one. Any other
/// value is data, held as written (clause 4.6.4).
fn property_value<'n, N: CompactNode<'n>>(attribute: &str, node: N, name: RefusedMember) -> Result<NgsiLdValue, NodeReadError> {
    if attribute == compact_properties::SCOPE {
        return string_member(node, name).map(NgsiLdValue::from);
    }
    ngsi_ld_value(node, name)
}

/// A member the data types type as a String or String[], such as
/// `entityIdSealed` (clause 4.5.2.2). A string, or an array of strings, each
/// written bare or as a value object, as a client may write one under a
/// context with a default `@language` or `@direction` (JSON-LD 1.1 API section
/// 6.3.2), is held as the bare string or strings, which carry no language or
/// direction. Anything else is held as written, for the expansion to admit or
/// refuse.
pub(crate) fn string_member<'n, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<JsonLiteral, NodeReadError> {
    let bare = match node.shape() {
        NodeShape::Array(items) => items
            .into_iter()
            .map(string_text)
            .collect::<Option<Vec<_>>>()
            .map(|texts| JsonLiteral::admit_value(&texts)),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => {
            string_text(node).map(|text| JsonLiteral::admit_value(text.as_ref()))
        }
    };
    match bare {
        Some(admitted) => admitted.map_err(|source| refused_member(name, NodeRefusal::Literal { member: name, source })),
        None => json(node, name),
    }
}

/// The string `node` is, bare or as a value object, `None` for any other
/// node.
fn string_text<'n, N: CompactNode<'n>>(node: N) -> Option<Cow<'n, str>> {
    string_literal(node).ok().flatten().map(|literal| literal.text)
}

/// A Property's value or previous value.
pub(crate) fn ngsi_ld_value<'n, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<NgsiLdValue, NodeReadError> {
    NgsiLdValue::of_value_member(node).map_err(|refusal| refused_member(name, value_refusal(name, refusal)))
}

/// A `GeoProperty` value.
pub(crate) fn geo_value<'n, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<GeoPropertyValue, NodeReadError> {
    GeoPropertyValue::from_node(node).map_err(|refusal| refused_member(name, geo_refusal(name, refusal)))
}

/// A `ListProperty` value list: an array of values.
pub(crate) fn value_list<'n, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<Vec<NgsiLdValue>, NodeReadError> {
    match node.shape() {
        NodeShape::Array(items) => items
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                NgsiLdValue::of_value_member(item).map_err(|refusal| {
                    NodeReadError::from(value_refusal(name, refusal))
                        .within_element(index)
                        .within_member(&name.to_string())
                })
            })
            .collect(),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => {
            Err(refused_member(name, NodeRefusal::NotAnArray { member: name }))
        }
    }
}

/// A `JsonProperty` literal: the JSON value as written.
pub(crate) fn json<'n, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<JsonLiteral, NodeReadError> {
    node.literal()
        .map_err(|source| refused_member(name, NodeRefusal::Literal { member: name, source }))
}
