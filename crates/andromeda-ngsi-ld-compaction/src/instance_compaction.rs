//! Compacting the attributes of entity state, instance by instance.
//!
//! A stored instance is the node `{"@type": [family], <carrier>, <members>,
//! <sub-attributes>}` (clause 4.5); its `datasetId` is the key the model holds
//! it under, written back as the member it was stored as. The clause 4.8
//! `createdAt` and `modifiedAt` of a top-level instance are left out of a
//! representation that did not ask for `sysAttrs` (Table 5.2.14-1); those of a
//! sub-attribute instance are written as stored.

use crate::{
    carrier_items,
    compacted::Compacted,
    compacted_object_builder::CompactedObjectBuilder,
    compacted_type::CompactedType,
    expanded_item::{ExpandedItem, StoredInstance},
    reserved_terms::ReservedMember,
    selected_for::{Property, TypeName},
    undecidable::Undecidable,
    walk::Walk,
};
use andromeda_ngsi_ld_entity::{
    attributes::Attributes,
    document::value_carrier::ValueCarrier,
    entity_types::EntityTypes,
    family_value::FamilyValue,
    value_mode::Stored,
};
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier, reference::NgsiLdReference};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use std::sync::Arc;

/// The items of one stored member.
type StoredItems<'a> = Vec<ExpandedItem<'a, Stored>>;

impl Walk<'_> {
    /// Compact every attribute of `attributes` into `result`.
    pub(crate) fn compact_stored_attributes<'a>(
        &mut self,
        result: &mut CompactedObjectBuilder<'a>,
        attributes: &'a Attributes,
        system_times: SysAttrsInclusion,
    ) -> Result<(), Undecidable> {
        for (name, instances) in attributes.iter() {
            let Some(key) = self.terms.attribute_key(name.as_str())? else {
                continue;
            };
            let items = instances.iter().map(|(dataset_id, instance)| {
                ExpandedItem::<Stored>::StoredInstance(StoredInstance {
                    instance,
                    dataset_id,
                    system_times,
                })
            });
            self.compact_attribute(result, &key, items)?;
        }
        Ok(())
    }

    /// Compact one stored instance node.
    pub(crate) fn compact_stored_instance<'a>(&mut self, stored: &StoredInstance<'a>) -> Result<Compacted<'a>, Undecidable> {
        let family = self.types.type_value(TypeName::Family(stored.instance.value().family()))?;
        self.members().compact_stored_members(stored, family)
    }

    /// Compact one stored instance node of the type `family` compacted to, in
    /// the active context.
    fn compact_stored_members<'a>(&mut self, stored: &StoredInstance<'a>, family: Option<CompactedType>) -> Result<Compacted<'a>, Undecidable> {
        let instance = stored.instance;
        let value = instance.value();
        let mut result = CompactedObjectBuilder::with_capacity(stored_instance_members(stored));
        self.write_identity(&mut result, None, &[family])?;
        self.compact_family_value(&mut result, value)?;
        let observed_at = instance.observed_at().map(|instant| instant.to_string());
        let expires_at = instance.expires_at().map(|instant| instant.to_string());
        self.compact_date_time(&mut result, ReservedMember::ObservedAt, observed_at.as_deref())?;
        self.compact_date_time(&mut result, ReservedMember::ExpiresAt, expires_at.as_deref())?;
        if stored.system_times == SysAttrsInclusion::Include {
            let created_at = instance.created_at().map(|instant| instant.to_string());
            let modified_at = instance.modified_at().map(|instant| instant.to_string());
            self.compact_date_time(&mut result, ReservedMember::CreatedAt, created_at.as_deref())?;
            self.compact_date_time(&mut result, ReservedMember::ModifiedAt, modified_at.as_deref())?;
        }
        let dataset_id = stored.dataset_id.map(|dataset_id| ExpandedItem::stored_reference(dataset_id.as_uri()));
        self.compact_reference(&mut result, ReservedMember::DatasetId, dataset_id)?;
        self.compact_stored_attributes(&mut result, instance.sub_attributes(), stored.system_times)?;
        Ok(Compacted::Object(result.finish()))
    }

    /// Compact the `entityIdSealed` and `entityTypeSealed` members (clause
    /// 4.5.2.2): the identifier a plain string, the types references, as the
    /// core `@context` expands them.
    pub(crate) fn compact_seals<'a>(
        &mut self,
        result: &mut CompactedObjectBuilder<'a>,
        entity_id: Option<&Identifier>,
        entity_types: Option<&EntityTypes>,
    ) -> Result<(), Undecidable> {
        if let Some(entity_id) = entity_id {
            let item: [ExpandedItem<'a, Stored>; 1] = [ExpandedItem::text(entity_id.as_str())];
            self.compact_property(result, Property::Reserved(ReservedMember::EntityIdSealed), &item)?;
        }
        if let Some(entity_types) = entity_types {
            let items: StoredItems<'a> = carrier_items::named_references(self.terms, entity_types.as_slice().iter().map(EntityTypeName::as_str));
            self.compact_property(result, Property::Reserved(ReservedMember::EntityTypeSealed), &items)?;
        }
        Ok(())
    }

    /// Compact a `DateTime` member, when present.
    pub(crate) fn compact_date_time(&mut self, result: &mut CompactedObjectBuilder<'_>, member: ReservedMember, text: Option<&str>) -> Result<(), Undecidable> {
        let Some(text) = text else {
            return Ok(());
        };
        let item: [ExpandedItem<'_, Stored>; 1] = [ExpandedItem::DateTime(Arc::from(text))];
        self.compact_property(result, Property::Reserved(member), &item)
    }

    /// Compact a member holding one node reference, when present.
    pub(crate) fn compact_reference<'a>(
        &mut self,
        result: &mut CompactedObjectBuilder<'a>,
        member: ReservedMember,
        reference: Option<ExpandedItem<'a, Stored>>,
    ) -> Result<(), Undecidable> {
        let Some(reference) = reference else {
            return Ok(());
        };
        self.compact_property(result, Property::Reserved(member), &[reference])
    }

    /// Compact a family's value carrier and the members only that family
    /// defines.
    fn compact_family_value<'a>(&mut self, result: &mut CompactedObjectBuilder<'a>, value: &'a FamilyValue) -> Result<(), Undecidable> {
        let carrier = ReservedMember::carrier(ValueCarrier::of(value.family()));
        let items: StoredItems<'a> = match value {
            FamilyValue::Property { values, .. } => ExpandedItem::of_values(values.as_slice(), self.terms)?,
            FamilyValue::Proof(proof) => ExpandedItem::of_values(proof.values(), self.terms)?,
            FamilyValue::GeoProperty { geometry, .. } => carrier_items::geometry(geometry),
            FamilyValue::Relationship { objects, .. } => carrier_items::stored_references(objects.iter()),
            FamilyValue::LanguageProperty { entries, .. } => carrier_items::language_entries(entries),
            FamilyValue::VocabProperty { vocab, .. } => carrier_items::named_references(self.terms, vocab.iter().map(NgsiLdReference::as_str)),
            FamilyValue::JsonProperty { json, .. } => carrier_items::json_literals(json.as_slice()),
            FamilyValue::ListProperty { items, .. } => carrier_items::value_list(items, self.terms)?,
            FamilyValue::ListRelationship { objects, .. } => carrier_items::object_list(objects),
        };
        self.compact_property(result, Property::Reserved(carrier), &items)?;
        if let Some(proof) = value.proof() {
            self.compact_seals(result, Some(proof.seals().entity_id()), Some(proof.seals().entity_types()))?;
        }
        if let Some(unit_code) = value.unit_code() {
            let item: [ExpandedItem<'a, Stored>; 1] = [ExpandedItem::text(unit_code.as_str())];
            self.compact_property(result, Property::Reserved(ReservedMember::UnitCode), &item)?;
        }
        let value_type = value
            .value_type()
            .map(|value_type| ExpandedItem::Reference(self.terms.named_target(value_type.as_str())));
        self.compact_reference(result, ReservedMember::ValueType, value_type)?;
        if !value.object_types().is_empty() {
            let items: StoredItems<'a> = carrier_items::named_references(self.terms, value.object_types().iter().map(NgsiLdReference::as_str));
            self.compact_property(result, Property::Reserved(ReservedMember::ObjectType), &items)?;
        }
        Ok(())
    }
}

/// How many members the node of `stored` is written with at most: its type,
/// its value carrier, the members it holds and its sub-attributes.
fn stored_instance_members(stored: &StoredInstance<'_>) -> usize {
    let instance = stored.instance;
    let value = instance.value();
    let system_times = match stored.system_times {
        SysAttrsInclusion::Include => usize::from(instance.created_at().is_some()) + usize::from(instance.modified_at().is_some()),
        SysAttrsInclusion::Strip => 0,
    };
    2 + 2 * usize::from(value.proof().is_some())
        + usize::from(value.unit_code().is_some())
        + usize::from(value.value_type().is_some())
        + usize::from(!value.object_types().is_empty())
        + usize::from(instance.observed_at().is_some())
        + usize::from(instance.expires_at().is_some())
        + system_times
        + usize::from(stored.dataset_id.is_some())
        + instance.sub_attributes().len()
}
