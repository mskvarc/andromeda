//! The compact JSON the JSON-LD processor expands when the typed walk declines a
//! request: the request's serialization, with the NGSI-LD Null the walk reads as
//! the value of a concise Property written as that Property.
//!
//! The processor reads a request as JSON-LD, where a Null written as a whole
//! member is a plain string value. NGSI-LD reads it otherwise (clauses 4.5.0
//! and 4.5.2.3): below the top level it is always the value of a concise
//! Property, which the model writes itself when it writes a sub-attribute, and at
//! the top level either the same or, for a merge fragment or a notification,
//! the deletion of the whole member. The typed walk makes that decision as it
//! expands; a request the walk declines is written for the processor with the
//! decision already made.
//!
//! A member written under a term that redefines its core term is written under
//! that term with its value as written, for the processor to expand as the
//! request's `@context` defines it; the typed model holds no reading of it.

use crate::{
    error::ExpansionError,
    normalization::Normalization,
    written_member::{WrittenMember, WrittenMemberRef},
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time::rendering::instant_text};
use andromeda_ngsi_ld_model::{
    attribute::{inline_entity::InlineEntity, instance::AttributeValue, merge_member::MergeMember, nested_null::NullProperty, one_or_many::OneOrMany},
    entity::{Entity, EntityPatch},
    entity_type::EntityTypeValue,
    scope_member::ScopeMember,
};
use andromeda_ngsi_ld_representation::redefined_members::RedefinedMembers;
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use chrono::{DateTime, Utc};
use serde::{Serialize, Serializer, ser::SerializeMap};

/// One top-level attribute member as the processor is handed it.
struct ProcessorMember<'a, M> {
    /// The member.
    member: &'a M,
    /// What a Null written in place of the whole member is.
    normalization: Normalization,
}

impl<M: WrittenMember> Serialize for ProcessorMember<'_, M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let is_null = match self.member.written() {
            WrittenMemberRef::Attribute(member) => matches!(member, AttributeValue::NgsiLdNull),
            WrittenMemberRef::Merge(member) => matches!(member, MergeMember::NgsiLdNull),
        };
        match (is_null, self.normalization) {
            (true, Normalization::Entity) => NullProperty.serialize(serializer),
            (true, Normalization::MemberDeletions) | (false, Normalization::Entity | Normalization::MemberDeletions) => self.member.serialize(serializer),
        }
    }
}

/// The entity members clause 5.2.4 defines, written beside the attributes.
struct EntityMembers<'a> {
    /// The identifier, when the request names one.
    id: Option<&'a Identifier>,
    /// The types, when the request names any.
    type_: Option<&'a EntityTypeValue>,
    /// The Scope.
    scope: Option<&'a ScopeMember>,
    /// The expiry.
    expires_at: Option<&'a DateTime<Utc>>,
    /// The system times: creation, modification, deletion.
    system: [Option<&'a DateTime<Utc>>; 3],
    /// The members written under a term that redefines their core term.
    redefined: &'a RedefinedMembers,
}

impl EntityMembers<'_> {
    /// Write the members into `map`.
    fn write<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
        if let Some(id) = self.id {
            map.serialize_entry(keyword::ID_ALIAS, id)?;
        }
        if let Some(type_) = self.type_ {
            map.serialize_entry(keyword::TYPE_ALIAS, type_)?;
        }
        if let Some(scope) = self.scope {
            map.serialize_entry(compact_properties::SCOPE, scope)?;
        }
        if let Some(expires_at) = self.expires_at {
            map.serialize_entry(compact_properties::EXPIRES_AT, &instant_text(*expires_at))?;
        }
        for (name, instant) in [compact_properties::CREATED_AT, compact_properties::MODIFIED_AT, compact_properties::DELETED_AT]
            .into_iter()
            .zip(self.system)
        {
            if let Some(instant) = instant {
                map.serialize_entry(name, &instant_text(*instant))?;
            }
        }
        self.redefined.write_into(map)
    }
}

/// An entity as the processor is handed it.
struct ProcessorEntity<'a, M> {
    /// The entity.
    entity: &'a Entity<M>,
    /// What a Null written in place of a whole member is.
    normalization: Normalization,
}

impl<M: WrittenMember> Serialize for ProcessorEntity<'_, M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let entity = self.entity;
        let mut map = serializer.serialize_map(None)?;
        EntityMembers {
            id: Some(&entity.id),
            type_: Some(&entity.type_),
            scope: entity.scope.as_ref(),
            expires_at: entity.expires_at.as_ref(),
            system: [entity.created_at.as_ref(), entity.modified_at.as_ref(), entity.deleted_at.as_ref()],
            redefined: &entity.redefined,
        }
        .write(&mut map)?;
        for (name, member) in entity.attribute_members() {
            map.serialize_entry(
                name,
                &ProcessorMember {
                    member,
                    normalization: self.normalization,
                },
            )?;
        }
        map.end()
    }
}

/// An entity fragment as the processor is handed it.
struct ProcessorPatch<'a, M> {
    /// The fragment.
    patch: &'a EntityPatch<M>,
    /// What a Null written in place of a whole member is.
    normalization: Normalization,
}

impl<M: WrittenMember> Serialize for ProcessorPatch<'_, M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let patch = self.patch;
        let mut map = serializer.serialize_map(None)?;
        EntityMembers {
            id: patch.id.as_ref(),
            type_: patch.type_.as_ref(),
            scope: patch.scope.as_ref(),
            expires_at: patch.expires_at.as_ref(),
            system: [None, None, None],
            redefined: &patch.redefined,
        }
        .write(&mut map)?;
        for (name, member) in patch.attribute_members() {
            map.serialize_entry(
                name,
                &ProcessorMember {
                    member,
                    normalization: self.normalization,
                },
            )?;
        }
        map.end()
    }
}

/// The text of `entity` as the processor is handed it.
///
/// # Errors
///
/// Returns [`ExpansionError::CompactDocument`] when the request does not
/// serialize.
pub(crate) fn entity_text<M: WrittenMember>(entity: &Entity<M>, normalization: Normalization) -> Result<Vec<u8>, ExpansionError> {
    sonic_rs::to_vec(&ProcessorEntity { entity, normalization }).map_err(ExpansionError::CompactDocument)
}

/// The text of `patch` as the processor is handed it.
///
/// # Errors
///
/// As [`entity_text`].
pub(crate) fn patch_text<M: WrittenMember>(patch: &EntityPatch<M>, normalization: Normalization) -> Result<Vec<u8>, ExpansionError> {
    sonic_rs::to_vec(&ProcessorPatch { patch, normalization }).map_err(ExpansionError::CompactDocument)
}

/// The text of the one `member` written for the attribute `attribute`, as the
/// processor is handed it.
///
/// # Errors
///
/// As [`entity_text`].
pub(crate) fn attribute_text<M: WrittenMember>(attribute: &AttributeName, member: &M) -> Result<Vec<u8>, ExpansionError> {
    let written = OneAttribute {
        name: attribute.as_str(),
        member: ProcessorMember {
            member,
            normalization: Normalization::Entity,
        },
    };
    sonic_rs::to_vec(&written).map_err(ExpansionError::CompactDocument)
}

/// The Linked Entities a reader read out of a member held as written, as the
/// JSON literal the processor is handed in that member's place: each entity
/// written as [`entity_text`] writes one, one entity or an array as they were
/// written.
///
/// # Errors
///
/// Returns the [`JsonLiteralError`] of entities no JSON literal admits.
pub(crate) fn linked_entities_literal(entities: &InlineEntity) -> Result<JsonLiteral, JsonLiteralError> {
    match entities {
        OneOrMany::One(entity) => JsonLiteral::admit_value(&ProcessorEntity {
            entity,
            normalization: Normalization::Entity,
        }),
        OneOrMany::Many(entities) => JsonLiteral::admit_value(&ProcessorEntities(entities)),
    }
}

/// Entities as the processor is handed them, in order.
struct ProcessorEntities<'a>(&'a [Entity]);

impl Serialize for ProcessorEntities<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|entity| ProcessorEntity {
            entity,
            normalization: Normalization::Entity,
        }))
    }
}

/// The object `{"<attribute>": <member>}`.
struct OneAttribute<'a, M> {
    /// The attribute's name.
    name: &'a str,
    /// The member written under it.
    member: ProcessorMember<'a, M>,
}

impl<M: WrittenMember> Serialize for OneAttribute<'_, M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(self.name, &self.member)?;
        map.end()
    }
}
