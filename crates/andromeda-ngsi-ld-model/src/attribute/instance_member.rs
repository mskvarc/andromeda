//! What each member of a compact attribute instance is to the instance's
//! family (ETSI GS CIM 009 clause 5.2 and Tables 5.2.5-1 to 5.2.38-1).
//!
//! An instance names its family in `type`, or implies it (clause 4.5.2.3 and
//! its siblings). Each family has a member holding its value and one holding
//! the previous value `showChanges` reports, and some have members of their
//! own: `unitCode` on a Property, a `GeoProperty` and a `ListProperty`,
//! `valueType` on the property families,
//! `objectType` and the inline `entity` / `entityList` of a clause 4.5.23 join
//! on the relationship families. The system members of clauses 4.5.5, 4.5.7,
//! 4.8 and 4.22 belong to every family, and every other member is a
//! sub-attribute (clause 4.5.6), except `lang`: clause 4.15 has an answer
//! augment a converted `LanguageProperty` with it, "an additional non-reified
//! subproperty", so it says how the text was picked and is nothing the instance
//! holds. It is left unread wherever an instance is, so a client writing back
//! what it read stores no sub-attribute of that name. What a member is depends
//! on the family alone:
//! a `unitCode` beside a `ListProperty` value is a sub-attribute of that name,
//! exactly as the family's own members are in a decoded document.
//!
//! A member written under a term that redefines its core term is not judged:
//! it is held as written for the JSON-LD processor, and the family's value
//! member, when it is the one so written, is marked as held. A `GeoProperty`
//! value and a sub-attribute so held are made ready for the processor first,
//! each geometry written as a JSON string in them held as the object it
//! encodes. A sub-attribute whose name the context maps to null is left
//! unread, as expansion drops it (clause 5.5.7).

use crate::{
    attribute::{
        common_fields::CommonAttributeFields,
        instance::AttributeValue,
        member_reading::MemberReading,
        member_value_reading::{attribute_name, optional_dataset_member, optional_instance_id_member, optional_instant_member},
        structure_budget::{self, Recorded},
    },
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    unit_code_admission::{UnitCodeAdmission, unit_code_admission},
};
use andromeda_ngsi_ld_representation::{
    attribute_type_validation::AttributeNodeFault,
    compact_key_admission::member_name::{NameStanding, member_name_reading},
    compact_node::{CompactNode, NodeKind, compact_member_name::CompactMemberName},
    family_member_admission::{MemberAdmission, prohibited_member},
    proof_seal_admission::{ProofSealMember, proof_seal_admission},
    redefined_members::RedefinedMembers,
};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use foldhash::fast::RandomState;
use indexmap::IndexMap;
use std::borrow::Cow;

/// What one member of a compact instance is to its family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstanceMember {
    /// `type`, which names the family.
    Family,
    /// The member holding the family's value.
    Value,
    /// The member holding the family's previous value.
    Previous,
    /// `unitCode`, the own member of a Property, a `GeoProperty` (clause
    /// 4.7.3) and a `ListProperty` (clause 4.5.21.2).
    UnitCode,
    /// `valueType`, the property families' own.
    ValueType,
    /// `objectType`, the relationship families' own.
    ObjectType,
    /// `entity` or `entityList`, the linked entities of a join.
    Inline,
    /// `entityIdSealed` of the `ngsildproof` Property (clause 4.5.2.2).
    EntityIdSealed,
    /// `entityTypeSealed` of the `ngsildproof` Property (clause 4.5.2.2).
    EntityTypeSealed,
    /// `createdAt`.
    CreatedAt,
    /// `datasetId`.
    DatasetId,
    /// `deletedAt`.
    DeletedAt,
    /// `expiresAt`.
    ExpiresAt,
    /// `instanceId`.
    InstanceId,
    /// `modifiedAt`.
    ModifiedAt,
    /// `observedAt`.
    ObservedAt,
    /// `lang`, the language an answer picked (clause 4.15).
    Lang,
    /// Any other member: a sub-attribute.
    SubAttribute,
}

impl InstanceMember {
    /// What the member named `name` is to `family`, in an instance of the
    /// attribute named `attribute`.
    ///
    /// # Errors
    ///
    /// Returns [`AttributeNodeFault::ProofSealOutsideNgsildproof`] when `name`
    /// spells a seal standing where clause 4.5.2.2 does not admit it: the seals
    /// are "non-reified subproperties" of the `ngsildproof` Property alone, so
    /// elsewhere one is neither a member of the instance nor a sub-attribute it
    /// could be read as. Returns
    /// [`AttributeNodeFault::ValueMemberOfAnotherFamily`] when `name` is the
    /// value member of another family, which the "Prohibited" list of the
    /// family's clause forbids, so it is no sub-attribute either.
    fn of(attribute: &str, family: AttributeType, name: &str) -> Result<InstanceMember, AttributeNodeFault> {
        if let Some(seal) = ProofSealMember::of(name) {
            return match (proof_seal_admission(attribute, family, name), seal) {
                (MemberAdmission::Admitted, ProofSealMember::EntityIdSealed) => Ok(InstanceMember::EntityIdSealed),
                (MemberAdmission::Admitted, ProofSealMember::EntityTypeSealed) => Ok(InstanceMember::EntityTypeSealed),
                (MemberAdmission::Forbidden, refused) => Err(AttributeNodeFault::ProofSealOutsideNgsildproof(refused)),
            };
        }
        if let Some(member) = prohibited_member(family, name) {
            return Err(AttributeNodeFault::ValueMemberOfAnotherFamily { family, member });
        }
        Ok(match (name, family) {
            (keyword::TYPE_ALIAS, _) => InstanceMember::Family,
            (own, family) if own == family.compact_value_key() => InstanceMember::Value,
            (own, family) if own == family.previous_key() => InstanceMember::Previous,
            (compact_properties::UNIT_CODE, family) if family.defines_member(name) => InstanceMember::UnitCode,
            (compact_properties::VALUE_TYPE, family) if family.defines_member(name) => InstanceMember::ValueType,
            (compact_properties::OBJECT_TYPE, family) if family.defines_member(name) => InstanceMember::ObjectType,
            (compact_properties::ENTITY | compact_properties::ENTITY_LIST, family) if family.defines_member(name) => InstanceMember::Inline,
            (compact_properties::CREATED_AT, _) => InstanceMember::CreatedAt,
            (compact_properties::DATASET_ID, _) => InstanceMember::DatasetId,
            (compact_properties::DELETED_AT, _) => InstanceMember::DeletedAt,
            (compact_properties::EXPIRES_AT, _) => InstanceMember::ExpiresAt,
            (compact_properties::INSTANCE_ID, _) => InstanceMember::InstanceId,
            (compact_properties::MODIFIED_AT, _) => InstanceMember::ModifiedAt,
            (compact_properties::OBSERVED_AT, _) => InstanceMember::ObservedAt,
            (compact_properties::LANG, _) => InstanceMember::Lang,
            (_other, _) => InstanceMember::SubAttribute,
        })
    }
}

/// Whether the member named `name` of an instance of `family` of the
/// attribute named `attribute` is a sub-attribute (clause 4.5.6): a member
/// that is neither one of the family's own nor a system member, and that the
/// family's clause does not prohibit.
pub(crate) fn is_sub_attribute(attribute: &str, family: AttributeType, name: &str) -> bool {
    matches!(InstanceMember::of(attribute, family, name), Ok(InstanceMember::SubAttribute))
}

/// The family's value member, as the sorting found it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum SortedValue<N> {
    /// Written under the core term or a term that expands as it does.
    Node(N),
    /// Written under a term that redefines it, and held as written.
    Redefined,
}

/// The members of one compact instance, by what its family makes of them.
#[derive(Debug)]
pub(crate) struct InstanceMembers<'n, N> {
    /// The family's value member.
    pub(crate) value: Option<SortedValue<N>>,
    /// The family's previous-value member.
    pub(crate) previous: Option<N>,
    /// `unitCode`.
    pub(crate) unit_code: Option<N>,
    /// `valueType`.
    pub(crate) value_type: Option<N>,
    /// `objectType`.
    pub(crate) object_type: Option<N>,
    /// `entity` or `entityList`.
    pub(crate) inline: Option<N>,
    /// The `entityIdSealed` seal of an `ngsildproof` Property.
    pub(crate) entity_id_sealed: Option<N>,
    /// The `entityTypeSealed` seal of an `ngsildproof` Property.
    pub(crate) entity_type_sealed: Option<N>,
    /// The system members, by kind.
    pub(crate) system: SystemMembers<N>,
    /// The sub-attributes, by name, in written order, hashed as
    /// [`Entity::attrs`](crate::entity::Entity::attrs) is, each beside the
    /// attribute name its writer checked the name as, if one did.
    pub(crate) sub_attributes: IndexMap<Cow<'n, str>, (Option<&'n AttributeName>, N), RandomState>,
    /// The members written under a term that redefines their core term, held
    /// as written.
    pub(crate) redefined: RedefinedMembers,
}

/// The system members every family carries.
#[derive(Debug)]
pub(crate) struct SystemMembers<N> {
    /// `createdAt`.
    pub(crate) created_at: Option<N>,
    /// `datasetId`.
    pub(crate) dataset_id: Option<N>,
    /// `deletedAt`.
    pub(crate) deleted_at: Option<N>,
    /// `expiresAt`.
    pub(crate) expires_at: Option<N>,
    /// `instanceId`.
    pub(crate) instance_id: Option<N>,
    /// `modifiedAt`.
    pub(crate) modified_at: Option<N>,
    /// `observedAt`.
    pub(crate) observed_at: Option<N>,
}

impl<'n, N: CompactNode<'n>> InstanceMembers<'n, N> {
    /// Sort the members `members` of an instance of `family` of the attribute
    /// named `attribute`, handed over in written order; of a member written
    /// twice, the last counts, as a parsed object keeps it.
    ///
    /// # Errors
    ///
    /// Returns [`AttributeNodeFault::ProofSealOutsideNgsildproof`], located at
    /// the instance, for a seal clause 4.5.2.2 does not admit on it,
    /// [`AttributeNodeFault::ProofValueNotAnObject`] for an `ngsildproof`
    /// whose `value` is not one JSON object, and
    /// [`AttributeNodeFault::ValueMemberOfAnotherFamily`] for a value member
    /// the family's clause prohibits.
    pub(crate) fn sorted(
        attribute: &str,
        family: AttributeType,
        members: impl IntoIterator<Item = (CompactMemberName<'n>, N)>,
    ) -> Result<InstanceMembers<'n, N>, NodeReadError> {
        let mut sorted = InstanceMembers {
            value: None,
            previous: None,
            unit_code: None,
            value_type: None,
            object_type: None,
            inline: None,
            entity_id_sealed: None,
            entity_type_sealed: None,
            system: SystemMembers {
                created_at: None,
                dataset_id: None,
                deleted_at: None,
                expires_at: None,
                instance_id: None,
                modified_at: None,
                observed_at: None,
            },
            sub_attributes: IndexMap::default(),
            redefined: RedefinedMembers::default(),
        };
        // `common` reads the sub-attributes in this order until the
        // structure budget is spent, which it is by the time it reaches one
        // name more than the budget admits, read and not dropped: no name
        // held after that one is ever read, so none is held.
        let mut room = None;
        let mut read_names = 0_usize;
        for (name, member) in members {
            if let Some(term) = name.redefining_term() {
                sorted.hold_redefined(attribute, family, &name, term, member)?;
                continue;
            }
            if name == compact_properties::UNIT_CODE && unit_code_admission(family) == UnitCodeAdmission::Forbidden {
                return Err(NodeRefusal::UnitCodeForbidden {
                    attribute: attribute_name(attribute)?,
                    family,
                }
                .into());
            }
            let member_kind = InstanceMember::of(attribute, family, &name).map_err(|fault| NodeReadError::from(NodeRefusal::Shape(fault)))?;
            let slot = match member_kind {
                InstanceMember::Family | InstanceMember::Lang => continue,
                InstanceMember::Value => {
                    // A `GeoProperty` value held under a redefining term and
                    // past the position limit stands here as a node already,
                    // and keeps the write refused for its size (clause 6.3.2).
                    if !matches!(sorted.value, Some(SortedValue::Node(_))) {
                        sorted.value = Some(SortedValue::Node(member));
                    }
                    continue;
                }
                InstanceMember::Previous => &mut sorted.previous,
                InstanceMember::UnitCode => &mut sorted.unit_code,
                InstanceMember::ValueType => &mut sorted.value_type,
                InstanceMember::ObjectType => &mut sorted.object_type,
                InstanceMember::Inline => &mut sorted.inline,
                InstanceMember::EntityIdSealed => &mut sorted.entity_id_sealed,
                InstanceMember::EntityTypeSealed => &mut sorted.entity_type_sealed,
                InstanceMember::CreatedAt => &mut sorted.system.created_at,
                InstanceMember::DatasetId => &mut sorted.system.dataset_id,
                InstanceMember::DeletedAt => &mut sorted.system.deleted_at,
                InstanceMember::ExpiresAt => &mut sorted.system.expires_at,
                InstanceMember::InstanceId => &mut sorted.system.instance_id,
                InstanceMember::ModifiedAt => &mut sorted.system.modified_at,
                InstanceMember::ObservedAt => &mut sorted.system.observed_at,
                InstanceMember::SubAttribute => {
                    let (text, checked) = name.into_parts();
                    if sorted.sub_attributes.shift_remove(&text).is_none() {
                        if read_names > *room.get_or_insert_with(|| structure_budget::room(member, Recorded::Member).unwrap_or(usize::MAX)) {
                            continue;
                        }
                        if !member_name_reading(&text, NameStanding::Attribute, member.key_terms()).is_dropped() {
                            read_names += 1;
                        }
                    }
                    sorted.sub_attributes.insert(text, (checked, member));
                    continue;
                }
            };
            *slot = Some(member);
        }
        if attribute == compact_properties::NGSILDPROOF
            && let Some(SortedValue::Node(value)) = sorted.value
            && value.node_kind() != NodeKind::Object
        {
            return Err(NodeRefusal::Shape(AttributeNodeFault::ProofValueNotAnObject).into());
        }
        Ok(sorted)
    }

    /// The members every family shares: the system members, the
    /// sub-attributes but those whose name the context maps to null, and
    /// `redefined`, the members held as written.
    ///
    /// # Errors
    ///
    /// Returns [`NodeRefusal::Member`] for a system member that does not
    /// decode, [`NodeRefusal::AttributeName`] for a sub-attribute named by no
    /// attribute name, and the refusal of a sub-attribute.
    pub(crate) fn common(&self, redefined: RedefinedMembers) -> Result<CommonAttributeFields, NodeReadError> {
        let system = &self.system;
        let mut sub_attributes = IndexMap::with_capacity_and_hasher(self.sub_attributes.len(), RandomState::default());
        for (name, (checked, member)) in &self.sub_attributes {
            if structure_budget::is_spent(*member) {
                break;
            }
            let attribute_name = CompactMemberName::of_parts(Cow::Borrowed(&**name), *checked)
                .attribute_name()
                .map_err(|source| NodeReadError::from(NodeRefusal::AttributeName(source)).within_member(name))?;
            if member_name_reading(name, NameStanding::Attribute, member.key_terms()).is_dropped() {
                continue;
            }
            structure_budget::spend(*member, Recorded::Member);
            let value = AttributeValue::from_node(name, *member).map_err(|error| error.within_member(name))?;
            sub_attributes.insert(attribute_name, value);
        }
        Ok(CommonAttributeFields {
            created_at: optional_instant_member(system.created_at, RefusedMember::CreatedAt)?,
            dataset_id: optional_dataset_member(system.dataset_id)?,
            deleted_at: optional_instant_member(system.deleted_at, RefusedMember::DeletedAt)?,
            expires_at: optional_instant_member(system.expires_at, RefusedMember::ExpiresAt)?,
            instance_id: optional_instance_id_member(system.instance_id)?,
            modified_at: optional_instant_member(system.modified_at, RefusedMember::ModifiedAt)?,
            observed_at: optional_instant_member(system.observed_at, RefusedMember::ObservedAt)?,
            sub_attributes,
            redefined,
        })
    }
}

mod held_member;
