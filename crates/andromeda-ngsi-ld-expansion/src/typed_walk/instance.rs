//! Expanding one attribute instance of the typed compact model.
//!
//! Each member of the typed instance is expanded exactly as the member its
//! serialization writes would be, under the key that serialization writes it
//! with: a typed member is expanded from the node its serialization stands
//! for (the string it holds, or the JSON text it serializes to), an instant
//! stays the instant it is, a value held as a JSON literal is expanded in
//! place, and a geometry stays the positions the transport read it into.

use crate::{
    compact_walk::{
        element::{Expanded, expand_element, expand_shaped},
        literal::expand_instant,
        member::{Written, expand_member, expanded_member},
        object::{KeyedEntry, NodeBuilder},
    },
    decline::Decline,
    expanded_tree::{ExpandedGeometry, ExpandedItem},
    member_name::MemberName,
    term_scope::TermScope,
    typed_walk::{
        member_census,
        merge_instance::merge_expanded,
        written_field::{FieldNode, WrittenField, written_text},
    },
    written_member::{WrittenMember, WrittenMemberRef},
};
use andromeda_ngsi_ld_geometry::geometry::Geometry;
use andromeda_ngsi_ld_model::{
    attribute::{
        common_fields::CommonAttributeFields,
        geo_property_value::GeoPropertyValue,
        instance::{Attribute, AttributeValue},
        nested_null::NullProperty,
        value::NgsiLdValue,
        value_member::ValueMember,
    },
    formed_string::FormedString,
};
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeMembers, NodeShape, compact_member_name::CompactMemberName, string_node::StringNode};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword, ngsi_ld_null::NULL_URI};
use chrono::{DateTime, Utc};
use jsonld::Term;
use std::{borrow::Cow, slice::from_ref};

/// The expanded name and items of the entity member written under `key` in
/// `scope`; `None` for a key expansion drops.
fn attribute_expanded(member: &AttributeValue, scope: &TermScope<'_>, key: &str) -> Result<Option<(MemberName, Vec<ExpandedItem>)>, Decline> {
    let (instances, written) = match member {
        AttributeValue::Single(instance) => (from_ref(instance.as_ref()), Written::Single),
        AttributeValue::Multiple(instances) => (instances.as_slice(), Written::Array),
        // Below the top level the NGSI-LD Null is the value of a concise
        // Property (clause 4.5.2.3); only a whole top-level member is
        // deleted by it.
        AttributeValue::NgsiLdNull => return null_property(scope, key),
    };
    let Some(name) = member_name(scope, key)? else {
        return Ok(None);
    };
    let mut items = Vec::with_capacity(instances.len());
    for instance in instances {
        items.extend(instance_items(&scope.at_instance(), key, instance)?);
    }
    Ok(Some((name, expanded_member(scope, key, items, written)?)))
}

/// The expanded name and items of the member written under `key` in `scope`,
/// below the top of the document or as the top-level member a write does not
/// delete; `None` for a key expansion drops.
pub(crate) fn expanded<M: WrittenMember>(member: &M, scope: &TermScope<'_>, key: &str) -> Result<Option<(MemberName, Vec<ExpandedItem>)>, Decline> {
    match member.written() {
        WrittenMemberRef::Attribute(member) => attribute_expanded(member, scope, key),
        WrittenMemberRef::Merge(member) => merge_expanded(member, scope, key),
    }
}

/// The concise Property clause 4.5.2.3 reads the NGSI-LD Null written in place
/// of the member `key` as.
pub(crate) fn null_property(scope: &TermScope<'_>, key: &str) -> Result<Option<(MemberName, Vec<ExpandedItem>)>, Decline> {
    let Some(name) = member_name(scope, key)? else {
        return Ok(None);
    };
    Ok(expand_member(scope, key, written_text(&NullProperty)?.piece())?.map(|items| (name, items)))
}

/// Add the member `key` of `scope` to `node`, as its expansion reads it.
pub(crate) fn add_member<M: WrittenMember>(node: &mut NodeBuilder, scope: &TermScope<'_>, key: &str, member: &M) -> Result<(), Decline> {
    if let Some((name, items)) = expanded(member, scope, key)? {
        node.add_expanded(name, items);
    }
    Ok(())
}

/// Expand one instance written under `key` in `parent`, for its values to be
/// counted; one under a key expansion drops holds none.
pub(crate) fn count_instance(parent: &TermScope<'_>, key: &str, instance: &Attribute) -> Result<(), Decline> {
    match member_name(parent, key)? {
        Some(_name) => instance_items(parent, key, instance).map(|_items| ()),
        None => Ok(()),
    }
}

/// Expand one instance written under `key` in `parent`.
fn instance_items(parent: &TermScope<'_>, key: &str, instance: &Attribute) -> Result<Vec<ExpandedItem>, Decline> {
    if !instance.common().redefined.is_empty() {
        return Err(Decline::RedefinedTerm);
    }
    let scope = parent.object_scope(Some(key))?;
    let mut node = NodeBuilder::default();
    add_field(&mut node, &scope, keyword::TYPE_ALIAS, instance.attribute_type().short_name())?;
    family_members(&mut node, &scope, instance)?;
    common_members(&mut node, &scope, instance.common())?;
    Ok(node.finish(Some(key)).into_items())
}

/// The members of the instance's own family. The `previous...` member is the
/// output-only one clause 5.2.5 and its siblings ignore on writes, so it is
/// never expanded.
fn family_members(node: &mut NodeBuilder, scope: &TermScope<'_>, instance: &Attribute) -> Result<(), Decline> {
    match instance {
        Attribute::Property(property) => {
            add_value(node, scope, compact_properties::VALUE, read(&property.value)?)?;
            add_optional(node, scope, compact_properties::UNIT_CODE, property.unit_code.as_ref())?;
            add_optional(node, scope, compact_properties::VALUE_TYPE, property.value_type.as_ref())?;
            // Clause 4.5.2.2: the seals of `ngsildproof` are non-reified, each
            // written as the value it is.
            if let Some(seal) = &property.entity_id_sealed {
                add_json(node, scope, compact_properties::ENTITY_ID_SEALED, seal.piece())?;
            }
            if let Some(seal) = &property.entity_type_sealed {
                add_json(node, scope, compact_properties::ENTITY_TYPE_SEALED, seal.piece())?;
            }
            Ok(())
        }
        Attribute::Relationship(relationship) => {
            if relationship.entity.is_some() {
                return Err(Decline::OutputOnlyMember);
            }
            add_counted(
                node,
                scope,
                compact_properties::OBJECT,
                member_census::listed(read(&relationship.object)?),
                read(&relationship.object)?,
            )?;
            add_optional(node, scope, compact_properties::OBJECT_TYPE, relationship.object_type.as_ref())
        }
        Attribute::GeoProperty(geo_property) => {
            add_geo_value(node, scope, compact_properties::VALUE, read(&geo_property.value)?)?;
            add_optional(node, scope, compact_properties::UNIT_CODE, geo_property.unit_code.as_ref())?;
            add_optional(node, scope, compact_properties::VALUE_TYPE, geo_property.value_type.as_ref())
        }
        Attribute::VocabProperty(vocab_property) => {
            add_counted(
                node,
                scope,
                compact_properties::VOCAB,
                member_census::listed(read(&vocab_property.vocab)?),
                read(&vocab_property.vocab)?,
            )?;
            add_optional(node, scope, compact_properties::VALUE_TYPE, vocab_property.value_type.as_ref())
        }
        Attribute::LanguageProperty(language_property) => {
            add_counted(
                node,
                scope,
                compact_properties::LANGUAGE_MAP,
                member_census::language_map(read(&language_property.language_map)?),
                read(&language_property.language_map)?,
            )?;
            add_optional(node, scope, compact_properties::VALUE_TYPE, language_property.value_type.as_ref())
        }
        Attribute::JsonProperty(json_property) => {
            add_json(node, scope, compact_properties::JSON, read(&json_property.json)?.piece())?;
            add_optional(node, scope, compact_properties::VALUE_TYPE, json_property.value_type.as_ref())
        }
        Attribute::ListProperty(list_property) => {
            add_value_list(node, scope, read(&list_property.value_list)?)?;
            add_optional(node, scope, compact_properties::UNIT_CODE, list_property.unit_code.as_ref())?;
            add_optional(node, scope, compact_properties::VALUE_TYPE, list_property.value_type.as_ref())
        }
        Attribute::ListRelationship(list_relationship) => {
            if list_relationship.entity_list.is_some() {
                return Err(Decline::OutputOnlyMember);
            }
            add_counted(
                node,
                scope,
                compact_properties::OBJECT_LIST,
                member_census::object_list(read(&list_relationship.object_list)?),
                read(&list_relationship.object_list)?,
            )?;
            add_optional(node, scope, compact_properties::OBJECT_TYPE, list_relationship.object_type.as_ref())
        }
    }
}

/// The decoded value of a family's value member; a member held as written
/// for the processor is no value the walk expands.
fn read<T>(member: &ValueMember<T>) -> Result<&T, Decline> {
    member.read().ok_or(Decline::RedefinedTerm)
}

/// The members every family carries, sub-attributes included.
fn common_members(node: &mut NodeBuilder, scope: &TermScope<'_>, common: &CommonAttributeFields) -> Result<(), Decline> {
    add_optional(node, scope, compact_properties::CREATED_AT, common.created_at.as_ref())?;
    add_optional(node, scope, compact_properties::DATASET_ID, common.dataset_id.as_ref())?;
    add_optional(node, scope, compact_properties::DELETED_AT, common.deleted_at.as_ref())?;
    add_optional(node, scope, compact_properties::EXPIRES_AT, common.expires_at.as_ref())?;
    add_optional(node, scope, compact_properties::INSTANCE_ID, common.instance_id.as_ref())?;
    add_optional(node, scope, compact_properties::MODIFIED_AT, common.modified_at.as_ref())?;
    add_optional(node, scope, compact_properties::OBSERVED_AT, common.observed_at.as_ref())?;
    for (name, member) in &common.sub_attributes {
        add_member(node, scope, name.as_str(), member)?;
    }
    Ok(())
}

/// A Property `value`: the JSON as written, every value of it counted.
pub(crate) fn add_value(node: &mut NodeBuilder, scope: &TermScope<'_>, key: &str, value: &NgsiLdValue) -> Result<(), Decline> {
    add_json(node, &scope.in_value(), key, value.literal().piece())
}

/// A `GeoProperty` `value`: the geometry already read, whether written as an
/// object or as the clause 4.7.2 string encoding it, or the NGSI-LD Null as
/// written and in the form written, so it expands as written. A geometry read
/// past the position limit has no coordinates to expand and does not
/// serialize.
pub(crate) fn add_geo_value(node: &mut NodeBuilder, scope: &TermScope<'_>, key: &str, value: &GeoPropertyValue) -> Result<(), Decline> {
    match value {
        GeoPropertyValue::Geometry(geometry) => add_geometry(node, scope, key, geometry),
        GeoPropertyValue::Null(form) => add_field(node, scope, key, &FormedString::new(NULL_URI.as_str(), *form)),
        GeoPropertyValue::Oversized(_) => Err(Decline::CompactSerialization),
    }
}

/// A `ListProperty` `valueList`, item by item, as the array it serializes to,
/// every value of every item counted.
pub(crate) fn add_value_list(node: &mut NodeBuilder, scope: &TermScope<'_>, values: &[NgsiLdValue]) -> Result<(), Decline> {
    let key = compact_properties::VALUE_LIST;
    let Some(name) = member_name(scope, key)? else {
        return Ok(());
    };
    let item_scope = scope.in_value();
    let mut items = Vec::with_capacity(item_scope.value_capacity(values.len()));
    for value in values {
        items.extend(expand_element(&item_scope, Some(key), value.literal().piece())?.into_items());
    }
    node.add_expanded(name, expanded_member(scope, key, items, Written::Array)?);
    Ok(())
}

/// A geometry the transport already read into its positions.
fn add_geometry(node: &mut NodeBuilder, scope: &TermScope<'_>, key: &str, geometry: &Geometry) -> Result<(), Decline> {
    let Some(name) = member_name(scope, key)? else {
        return Ok(());
    };
    // A geometry written under a term with a scoped context would be
    // expanded under that context; the core GeoJSON terms it holds are
    // protected, but the walk does not assume so.
    if scope.has_scoped_context(key) {
        return Err(Decline::NestedScopedContext);
    }
    let items = vec![geometry_item(scope, key, geometry)?];
    node.add_expanded(name, expanded_member(scope, key, items, Written::Single)?);
    Ok(())
}

/// The item a geometry the transport already read stands for: its positions,
/// its `bbox`, and its foreign members (IETF RFC 7946 sections 5 and 6.1)
/// expanded as the members of the object written under `key`, as the processor
/// expands every member of a geometry object it reads. The object is the
/// foreign members in name order, each value read in place from the literal
/// it is held as. A foreign member the context maps to `@id`, such as the core
/// context's `id` (clause 4.4), gives the geometry node its identifier.
fn geometry_item(scope: &TermScope<'_>, key: &str, geometry: &Geometry) -> Result<ExpandedItem, Decline> {
    let mut expanded = ExpandedGeometry::bare(geometry.form().clone()); // clone: the returned geometry outlives the borrowed request, so it owns the form
    if let Some(members) = geometry.members() {
        expanded.bbox = members.bbox().copied();
        if !members.foreign().is_empty() {
            let foreign = members
                .foreign()
                .iter()
                .map(|(name, value)| (CompactMemberName::of_parts(Cow::Borrowed(name.as_ref()), None), value.piece()))
                .collect();
            match expand_shaped(scope, Some(key), NodeShape::Object(NodeMembers::new(foreign)))? {
                Expanded::One(ExpandedItem::Node(node)) if node.types.is_empty() => {
                    expanded.id = node.id;
                    expanded.foreign = node.members;
                }
                Expanded::Null => {}
                Expanded::One(ExpandedItem::Node(_) | ExpandedItem::Value(_) | ExpandedItem::Json(_) | ExpandedItem::List(_) | ExpandedItem::Geometry(_))
                | Expanded::Many(_) => return Err(Decline::MalformedJsonLd),
            }
        }
    }
    Ok(ExpandedItem::Geometry(Box::new(expanded)))
}

/// The member name `key` expands to, `None` for a key expansion drops.
pub(crate) fn member_name(scope: &TermScope<'_>, key: &str) -> Result<Option<MemberName>, Decline> {
    let term = scope.expand_key(key)?;
    match term.as_ref() {
        Term::Keyword(_) => Err(Decline::MalformedJsonLd),
        Term::Id(_) | Term::Null => Ok(MemberName::of(term)),
    }
}

/// A typed member written when present.
pub(crate) fn add_optional<F: WrittenField + ?Sized>(node: &mut NodeBuilder, scope: &TermScope<'_>, key: &str, field: Option<&F>) -> Result<(), Decline> {
    field.map_or(Ok(()), |field| add_field(node, scope, key, field))
}

/// A typed member holding `values` values by the census rule, counted before
/// it is written and expanded, so a member over the entity value limit is
/// refused without being held whole.
pub(crate) fn add_counted<F: WrittenField + ?Sized>(node: &mut NodeBuilder, scope: &TermScope<'_>, key: &str, values: usize, field: &F) -> Result<(), Decline> {
    scope.count_member(values)?;
    add_field(node, scope, key, field)
}

/// A typed member, expanded from the node it names.
pub(crate) fn add_field<F: WrittenField + ?Sized>(node: &mut NodeBuilder, scope: &TermScope<'_>, key: &str, field: &F) -> Result<(), Decline> {
    match field.node()? {
        FieldNode::String(text) => add_json(node, scope, key, StringNode::new(text)),
        FieldNode::Instant(instant) => add_instant(node, scope, key, instant),
        FieldNode::Json(text) => add_json(node, scope, key, text.piece()),
    }
}

/// An instant member, expanded as the scalar spelling it would be while the
/// expanded value holds the instant.
fn add_instant(node: &mut NodeBuilder, scope: &TermScope<'_>, key: &str, instant: DateTime<Utc>) -> Result<(), Decline> {
    let Some(name) = member_name(scope, key)? else {
        return Ok(());
    };
    // As for any scalar, a property-scoped context is one the precomputed
    // scoped contexts do not cover.
    if scope.has_scoped_context(key) {
        return Err(Decline::ScopedScalar);
    }
    scope.count_value()?;
    let items = vec![expand_instant(scope, key, instant)?];
    node.add_expanded(name, expanded_member(scope, key, items, Written::Single)?);
    Ok(())
}

/// A member held as JSON, expanded in place.
pub(crate) fn add_json<'n, N: CompactNode<'n>>(node: &mut NodeBuilder, scope: &TermScope<'_>, key: &str, value: N) -> Result<(), Decline> {
    node.add_json(scope, &KeyedEntry::new(scope, Cow::Borrowed(key), scope.expand_key(key)?, value)?)
}
