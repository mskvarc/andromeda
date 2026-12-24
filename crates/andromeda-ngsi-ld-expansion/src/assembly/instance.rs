//! Reading one expanded attribute instance as a written instance.
//!
//! The members of an instance are told apart by their expanded IRI: the family
//! value member, the members every family shares (clause 5.2.5 and its
//! siblings), the two data-integrity seals of clause 4.5.2.2, the output-only
//! members a write never stores, the `lang` an answer adds (clause 4.15), which
//! is passed over, and every other member, which is a sub-attribute. A
//! sub-attribute is read by this same reading, once per level of nesting and
//! about 30 KiB of stack per level in an unoptimized build, so every level runs
//! on sufficient stack.

use crate::{
    assembly::{
        attribute_member,
        expanded_value::expanded_values,
        member_value::{dataset_id, date_time, date_time_slot, instance_id, malformed, reference_slot, references_slot, system_instant, unit_code_slot},
        written_value::value_slot,
    },
    expanded_tree::{ExpandedItem, ExpandedNode},
};
use andromeda_native_stack::on_sufficient_stack;
use andromeda_ngsi_ld_entity::{
    document::{attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot, value_carrier::ValueCarrier, written_value::ValueSlot},
    entity_types::EntityTypes,
    expanded_value::ExpandedValue,
    member_shape::MemberShape,
    proof::{
        proof_seals::{sealed_entity_id, sealed_entity_types},
        written_seals::WrittenSeals,
    },
    refusal::EntityRefusal,
};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    identifier::Identifier,
    reference::NgsiLdReference,
    time::{date_time::NgsiLdDateTime, system_instant::SystemInstant},
};
use andromeda_ngsi_ld_vocabulary::{compact_to_expanded, expanded::properties};
use cefact_units::UnitCode;
use indexmap::IndexMap;

/// Read one expanded instance of `attribute`.
///
/// # Errors
///
/// Returns the refusal of the first member that is not what its expanded IRI
/// names.
pub(crate) fn instance_document(attribute: &AttributeName, node: ExpandedNode) -> Result<InstanceDocument, EntityRefusal> {
    on_sufficient_stack(|| read_instance(attribute, node))
}

/// Read one expanded instance of `attribute` on the stack the caller left.
fn read_instance(attribute: &AttributeName, node: ExpandedNode) -> Result<InstanceDocument, EntityRefusal> {
    if node.id.is_some() {
        return Err(malformed(attribute, MemberShape::Attribute));
    }
    let family = family(attribute, &node.types)?;
    let mut parts = InstanceParts::default();
    for (name, items) in node.members {
        parts.read(attribute, family, name.as_str(), items)?;
    }
    Ok(InstanceDocument::builder()
        .family(family)
        .dataset_id(parts.dataset_id)
        .value(parts.value.unwrap_or(ValueSlot::Absent))
        .observed_at(parts.observed_at)
        .expires_at(parts.expires_at)
        .unit_code(parts.unit_code)
        .value_type(parts.value_type)
        .object_types(parts.object_types)
        .created_at(parts.created_at)
        .modified_at(parts.modified_at)
        .deleted_at(parts.deleted_at)
        .instance_id(parts.instance_id)
        .proof_seals(WrittenSeals::new(parts.entity_id_sealed, parts.entity_types_sealed))
        .sub_attributes(parts.sub_attributes)
        .build())
}

/// The family an instance declares by its `@type`, if it declares one.
fn family(attribute: &AttributeName, types: &[String]) -> Result<Option<AttributeType>, EntityRefusal> {
    let mut declared = None;
    for type_iri in types {
        let family = AttributeType::from_expanded_iri(type_iri).ok_or(EntityRefusal::UnsupportedAttributeType)?;
        match declared {
            Some(previous) if previous != family => {
                return Err(EntityRefusal::SeveralFamilies {
                    attribute: attribute.clone(), // clone: the refusal outlives the borrowed attribute, so it owns a copy
                });
            }
            Some(_) | None => declared = Some(family),
        }
    }
    Ok(declared)
}

/// The members of one instance, read one at a time.
#[derive(Default)]
struct InstanceParts {
    /// The value member it carries, when it carries one.
    carrier: Option<ValueCarrier>,
    /// The value.
    value: Option<ValueSlot>,
    /// `datasetId`.
    dataset_id: Option<Identifier>,
    /// `observedAt`.
    observed_at: Option<Slot<NgsiLdDateTime>>,
    /// `expiresAt`.
    expires_at: Option<Slot<NgsiLdDateTime>>,
    /// `unitCode`.
    unit_code: Option<Slot<UnitCode>>,
    /// `valueType`.
    value_type: Option<Slot<NgsiLdReference>>,
    /// `objectType`.
    object_types: Option<Slot<Vec<NgsiLdReference>>>,
    /// `createdAt`.
    created_at: Option<SystemInstant>,
    /// `modifiedAt`.
    modified_at: Option<SystemInstant>,
    /// `deletedAt`.
    deleted_at: Option<NgsiLdDateTime>,
    /// `instanceId`.
    instance_id: Option<Identifier>,
    /// `entityIdSealed`.
    entity_id_sealed: Option<Identifier>,
    /// `entityTypeSealed`.
    entity_types_sealed: Option<EntityTypes>,
    /// The sub-attributes.
    sub_attributes: IndexMap<AttributeName, AttributeMember>,
}

impl InstanceParts {
    /// Read the member `name` of an instance of `attribute`.
    fn read(&mut self, attribute: &AttributeName, family: Option<AttributeType>, name: &str, items: Vec<ExpandedItem>) -> Result<(), EntityRefusal> {
        match ExpandedMember::of(name) {
            ExpandedMember::Carrier(carrier) => {
                if self.carrier.is_some() {
                    return Err(EntityRefusal::MemberForbidden {
                        attribute: Some(attribute.clone()), // clone: the refusal outlives the borrowed attribute, so it owns a copy
                        family,
                        member: name.parse::<AttributeName>().map_err(EntityRefusal::ExpandedAttributeName)?,
                    });
                }
                self.carrier = Some(carrier);
                self.value = Some(value_slot(attribute, family, carrier, items)?);
            }
            ExpandedMember::ObservedAt => self.observed_at = Some(date_time_slot(&items, attribute, MemberShape::ObservedAt)?),
            ExpandedMember::ExpiresAt => self.expires_at = Some(date_time_slot(&items, attribute, MemberShape::ExpiresAt)?),
            ExpandedMember::UnitCode => self.unit_code = Some(unit_code_slot(&items, attribute)?),
            ExpandedMember::ValueType => self.value_type = Some(reference_slot(&items, attribute, MemberShape::ValueType)?),
            ExpandedMember::ObjectType => self.object_types = Some(references_slot(&items, attribute, MemberShape::ObjectType)?),
            ExpandedMember::DatasetId => self.dataset_id = dataset_id(&items, attribute)?,
            ExpandedMember::InstanceId => self.instance_id = Some(instance_id(&items, attribute)?),
            ExpandedMember::CreatedAt => self.created_at = Some(system_instant(&items, attribute, MemberShape::CreatedAt)?),
            ExpandedMember::ModifiedAt => self.modified_at = Some(system_instant(&items, attribute, MemberShape::ModifiedAt)?),
            ExpandedMember::DeletedAt => self.deleted_at = Some(date_time(&items, attribute, MemberShape::DeletedAt)?),
            ExpandedMember::EntityIdSealed => {
                let values: Vec<ExpandedValue> = expanded_values(attribute, items)?;
                self.entity_id_sealed = Some(sealed_entity_id(&values).map_err(|fault| EntityRefusal::proof(attribute, fault))?);
            }
            ExpandedMember::EntityTypeSealed => {
                let values: Vec<ExpandedValue> = expanded_values(attribute, items)?;
                self.entity_types_sealed = Some(sealed_entity_types(&values).map_err(|fault| EntityRefusal::proof(attribute, fault))?);
            }
            ExpandedMember::Lang => {}
            ExpandedMember::OutputOnly => {
                return Err(EntityRefusal::OutputOnlyMember {
                    attribute: attribute.clone(), // clone: the refusal outlives the borrowed attribute, so it owns a copy
                    member: name.parse::<AttributeName>().map_err(EntityRefusal::ExpandedAttributeName)?,
                });
            }
            ExpandedMember::SubAttribute => {
                let member = name.parse::<AttributeName>().map_err(EntityRefusal::ExpandedAttributeName)?;
                let written = attribute_member(&member, items)?;
                self.sub_attributes.insert(member, written);
            }
        }
        Ok(())
    }
}

/// What one member of an expanded attribute instance is, by its expanded IRI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExpandedMember {
    /// The value member of a family.
    Carrier(ValueCarrier),
    /// `observedAt`.
    ObservedAt,
    /// `expiresAt`.
    ExpiresAt,
    /// `unitCode`.
    UnitCode,
    /// `valueType`.
    ValueType,
    /// `objectType`.
    ObjectType,
    /// `datasetId`.
    DatasetId,
    /// `instanceId`.
    InstanceId,
    /// `createdAt`.
    CreatedAt,
    /// `modifiedAt`.
    ModifiedAt,
    /// `deletedAt`.
    DeletedAt,
    /// `entityIdSealed`.
    EntityIdSealed,
    /// `entityTypeSealed`.
    EntityTypeSealed,
    /// `lang`, the language an answer picked (clause 4.15).
    Lang,
    /// A member NGSI-LD writes only in responses or in the Temporal API.
    OutputOnly,
    /// Any other member: a sub-attribute.
    SubAttribute,
}

impl ExpandedMember {
    /// What the member whose expanded IRI is `iri` is to its instance.
    pub(crate) fn of(iri: &str) -> ExpandedMember {
        if let Some(carrier) = ValueCarrier::from_iri(iri) {
            ExpandedMember::Carrier(carrier)
        } else if iri == properties::OBSERVED_AT.as_str() {
            ExpandedMember::ObservedAt
        } else if iri == properties::EXPIRES_AT.as_str() {
            ExpandedMember::ExpiresAt
        } else if iri == properties::UNIT_CODE.as_str() {
            ExpandedMember::UnitCode
        } else if iri == properties::VALUE_TYPE.as_str() {
            ExpandedMember::ValueType
        } else if iri == properties::OBJECT_TYPE.as_str() {
            ExpandedMember::ObjectType
        } else if iri == properties::DATASET_ID.as_str() {
            ExpandedMember::DatasetId
        } else if iri == properties::INSTANCE_ID.as_str() {
            ExpandedMember::InstanceId
        } else if iri == properties::CREATED_AT.as_str() {
            ExpandedMember::CreatedAt
        } else if iri == properties::MODIFIED_AT.as_str() {
            ExpandedMember::ModifiedAt
        } else if iri == properties::DELETED_AT.as_str() {
            ExpandedMember::DeletedAt
        } else if iri == properties::ENTITY_ID_SEALED.as_str() {
            ExpandedMember::EntityIdSealed
        } else if iri == properties::ENTITY_TYPE_SEALED.as_str() {
            ExpandedMember::EntityTypeSealed
        } else if iri == properties::LANG.as_str() {
            ExpandedMember::Lang
        } else if is_output_only(iri) {
            ExpandedMember::OutputOnly
        } else {
            ExpandedMember::SubAttribute
        }
    }
}

/// Whether a member is one NGSI-LD writes only in responses or in the
/// Temporal API, never in an attribute instance: a family's `previous...`
/// member (clause 5.2.5 and its siblings), an inline join (`entity`,
/// `entityList`), a member of the simplified temporal representation
/// (`values`, `objects`, ...) or `scope`, which
/// belongs to the entity (clause 4.18).
fn is_output_only(iri: &str) -> bool {
    [properties::ENTITY, properties::ENTITY_LIST, properties::SCOPE]
        .iter()
        .any(|member| member.as_str() == iri)
        || AttributeType::ALL
            .iter()
            .any(|family| compact_to_expanded(family.previous_key()) == Some(iri) || family.expanded_temporal_values_key_str() == iri)
}
